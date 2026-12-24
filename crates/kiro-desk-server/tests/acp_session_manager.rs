//! End-to-end integration tests for `AcpClient`, `KiroProcess`, `EventStore`,
//! `ActivityTracker`, `TurnState`, and `SessionManager` against a mock ACP process.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use kiro_desk_core::config::Config;
use kiro_desk_core::db::{Database, PermissionMode, TurnEndingKind};
use kiro_desk_server::acp::KiroSpawnConfig;
use kiro_desk_server::protocol::{
    KiroDeskEvent, KiroDeskEventPayload, LastTurnStatus, OfficeSessionsResponse,
    PromptContentBlock, SessionLiveness, SubagentStatus, WaitingFor,
};
use kiro_desk_server::session::{
    ActivityKind, CreateChatOptions, ManagerNotification, OfficeAgent, OfficeAgentStatus,
    OfficeHub, OfficeRole, SessionError, SessionManager, SessionManagerOptions,
};
use serde_json::Value;
use tempfile::TempDir;

/// Self-contained Node.js mock ACP server simulating `kiro-cli acp --agent-engine v3`.
///
/// Behavior is triggered by prompt text keywords:
/// - `stream_basic`: sends unknown server request (verifies `-32601`), thought chunk, assistant
///   chunks, tool_call + tool_call_update, context_usage, focus_update, turn_completion, then ends.
/// - `burst_events`: emits 12 message chunks (for ring buffer wrap / resync testing).
/// - `perm_bash`: requests permission for `execute_bash` tool, then echoes outcome as chunk.
/// - `perm_read`: requests permission for `read_file` tool, then echoes outcome as chunk.
/// - `ask_choice`: emits `@kiro-desk/show_choice` tool_call + `_kiro/mcp/elicitation`, waits for
///   answer or `session/cancel`, echoes decision, and ends.
/// - `decline_other_elicitation`: sends `_kiro/mcp/elicitation` for a non-show_choice tool call
///   and verifies it is immediately declined.
/// - `run_subagent`: starts a subagent tool call (`kind: "agent-subtask"`), emits subagent's own
///   isolated updates (`agent_message_chunk` and `tool_call`), then finishes the parent call.
/// - `hold_turn`: keeps the turn open until `session/cancel` or `steer` arrives.
/// - `fail_turn`: writes stderr diagnostic and returns JSON-RPC error.
/// - `bg_job_start` / `bg_job_end`: sends `_kiro/job/update` for job `job-1` as running /
///   completed, then ends the turn.
const MOCK_ACP_SCRIPT: &str = r#"
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const sessionsDir = process.env.MOCK_SESSIONS_DIR;
const rpcLogFile = process.env.MOCK_RPC_LOG;
const writeFiles = process.env.MOCK_WRITE_FILES !== '0';

let nextSessionNum = 1;
let nextServerReqId = 1000;
const serverPending = new Map();
const sessions = new Map();
const activeTurns = new Map();

function logRpc(entry) {
  if (!rpcLogFile) return;
  fs.appendFileSync(rpcLogFile, JSON.stringify(entry) + '\n');
}

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\n');
}

function notify(method, params) {
  send({ jsonrpc: '2.0', method, params });
}

function serverRequest(method, params) {
  const id = `srv-${nextServerReqId++}`;
  return new Promise((resolve, reject) => {
    serverPending.set(id, { resolve, reject });
    send({ jsonrpc: '2.0', id, method, params });
  });
}

function persistSession(sid, cwd, modelId, effortLevel, messages) {
  if (!writeFiles || !sessionsDir) return;
  const dir = path.join(sessionsDir, 'ws-mock', sid);
  fs.mkdirSync(dir, { recursive: true });
  const now = new Date().toISOString();
  const meta = {
    id: sid,
    title: 'Mock Session',
    agentMode: 'kiro-desk',
    modelId: modelId || 'claude-sonnet-4',
    ...(effortLevel ? { effortLevel } : {}),
    workspacePaths: [cwd],
    createdAt: now,
    lastModifiedAt: now,
  };
  fs.writeFileSync(path.join(dir, 'session.json'), JSON.stringify(meta));
  const lines = messages.map((m) => JSON.stringify(m)).join('\n');
  fs.writeFileSync(path.join(dir, 'messages.jsonl'), lines ? lines + '\n' : '');
}

function appendPromptMessage(sid, msgId, text) {
  const sess = sessions.get(sid);
  if (!sess) return;
  sess.messages.push({
    id: msgId,
    timestamp: new Date().toISOString(),
    payload: {
      type: 'user',
      content: [{ type: 'text', text }],
    },
  });
  persistSession(sid, sess.cwd, sess.modelId, sess.effortLevel, sess.messages);
}

function configOptionsFor(modelId, effortLevel) {
  const opts = [
    {
      id: 'model',
      currentValue: modelId,
      options: [
        {
          value: 'claude-sonnet-4',
          name: 'Claude Sonnet 4',
          _meta: { kiro: { effortLevels: ['low', 'medium', 'high'], defaultEffortLevel: 'medium' } },
        },
        {
          value: 'claude-opus-4',
          name: 'Claude Opus 4',
          _meta: { kiro: { effortLevels: ['low', 'medium', 'high'], defaultEffortLevel: 'high' } },
        },
      ],
    },
  ];
  if (effortLevel) {
    opts.push({ id: 'effortLevel', currentValue: effortLevel });
  }
  return opts;
}

async function handlePrompt(id, params) {
  const sid = params.sessionId;
  const text = (params.prompt || []).map((b) => b.text || '').join('');
  const sess = sessions.get(sid) || { cwd: process.cwd(), modelId: 'claude-sonnet-4', effortLevel: null, messages: [], promptSeq: 0 };
  sess.promptSeq += 1;
  const msgId = `msg-${sess.promptSeq}`;
  appendPromptMessage(sid, msgId, text);

  notify('session/update', {
    sessionId: sid,
    update: {
      sessionUpdate: 'session_info_update',
      _meta: { kiro: { kind: 'user_message_id_assigned', userMessageId: msgId } },
    },
  });

  if (text.includes('stream_basic')) {
    // 1. Unknown server request must receive -32601 immediately and not hang.
    const unknownRes = await serverRequest('_kiro/unknown_probe', { foo: 'bar' });
    logRpc({ kind: 'unknown_probe_response', response: unknownRes });

    // 2. Thought + assistant chunks + tool call + tool update + metadata + title + stats.
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_thought_chunk', content: { type: 'text', text: 'Thinking...' } },
    });
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Hello ' } },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call',
        toolCallId: 'tc-read-1',
        title: 'Read README.md',
        kind: 'read',
        status: 'in_progress',
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call_update',
        toolCallId: 'tc-read-1',
        status: 'completed',
        rawOutput: { lines: 42 },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'world!' } },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'session_info_update',
        _meta: {
          kiro: {
            kind: 'context_usage',
            usagePercentage: 33.5,
            breakdown: { yourPrompts: { percent: 10 }, kiroResponses: { percent: 23.5 } },
          },
        },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'session_info_update',
        _meta: { kiro: { kind: 'focus_update', title: 'Greeting Session' } },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'session_info_update',
        _meta: {
          kiro: {
            kind: 'turn_completion',
            elapsedTime: 1250,
            promptTurnSummaries: [{ usage: 0.75, unit: 'credits' }],
          },
        },
      },
    });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('bg_job_start') || text.includes('bg_job_end')) {
    notify('_kiro/job/update', {
      sessionId: sid,
      id: 'job-1',
      kind: 'shell',
      description: 'long command',
      status: text.includes('bg_job_start') ? 'running' : 'completed',
      startedAt: new Date().toISOString(),
    });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('burst_events')) {
    for (let i = 1; i <= 12; i++) {
      notify('session/update', {
        sessionId: sid,
        update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `chunk-${i}` } },
      });
    }
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('perm_bash') || text.includes('perm_read')) {
    const isBash = text.includes('perm_bash');
    const permRes = await serverRequest('session/request_permission', {
      sessionId: sid,
      toolCall: {
        toolCallId: isBash ? 'tc-bash' : 'tc-read',
        title: isBash ? 'execute_bash: ls -la' : 'read_file: Cargo.toml',
        kind: isBash ? 'execute' : 'read',
      },
      options: [
        { optionId: 'always-opt', name: 'Always', kind: 'allow_always' },
        { optionId: 'allow-opt', name: 'Allow once', kind: 'allow_once' },
        { optionId: 'reject-opt', name: 'Reject', kind: 'reject_once' },
      ],
    });
    logRpc({ kind: 'permission_result', tool: isBash ? 'bash' : 'read', result: permRes.result });
    const outcomeStr = JSON.stringify(permRes.result?.outcome || null);
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `perm:${outcomeStr}` } },
    });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('ask_choice')) {
    let cancelled = false;
    activeTurns.set(sid, {
      onCancel() {
        cancelled = true;
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call',
        toolCallId: 'tc-choice-1',
        title: '@kiro-desk/show_choice',
        status: 'in_progress',
        rawInput: {
          questions: [
            {
              question: 'Which framework?',
              options: [{ label: 'Axum' }, { label: 'Actix' }],
            },
          ],
        },
        _meta: { kiro: { serverName: 'kiro-desk' } },
      },
    });
    const elRes = await serverRequest('_kiro/mcp/elicitation', {
      sessionId: sid,
      toolCallId: 'tc-choice-1',
      elicitation: { mode: 'form', message: 'Pick one' },
    });
    activeTurns.delete(sid);
    logRpc({ kind: 'elicitation_result', result: elRes.result });
    if (cancelled || elRes.result?.action === 'cancel') {
      send({ jsonrpc: '2.0', id, result: { stopReason: 'cancelled' } });
      return;
    }
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: `choice:${JSON.stringify(elRes.result)}` },
      },
    });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('decline_other_elicitation')) {
    const elRes = await serverRequest('_kiro/mcp/elicitation', {
      sessionId: sid,
      toolCallId: 'tc-other-mcp',
      elicitation: { mode: 'form', message: 'Untrusted server' },
    });
    logRpc({ kind: 'other_elicitation_result', result: elRes.result });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('run_subagent')) {
    // Parent starts subagent tool call (kind == 'agent-subtask')
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call',
        toolCallId: 'tc-sub-1',
        title: 'Research agent',
        status: 'in_progress',
        rawInput: { name: 'researcher' },
        _meta: { kiro: { kind: 'agent-subtask', agentSubtaskId: 'sub-42' } },
      },
    });
    // Subagent's OWN updates (agentSubtaskId present, kind != 'agent-subtask') -> MUST be isolated!
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: 'SECRET_SUBAGENT_TEXT' },
        _meta: { kiro: { agentSubtaskId: 'sub-42' } },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call',
        toolCallId: 'sub-tc-99',
        title: 'Reading main.rs',
        status: 'in_progress',
        _meta: { kiro: { agentSubtaskId: 'sub-42' } },
      },
    });
    // Parent finishes subagent tool call
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'tool_call_update',
        toolCallId: 'tc-sub-1',
        status: 'completed',
        _meta: { kiro: { kind: 'agent-subtask', agentSubtaskId: 'sub-42' } },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Parent done.' } },
    });
    send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
    return;
  }

  if (text.includes('hold_turn')) {
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Working...' } },
    });
    await new Promise((resolve) => {
      activeTurns.set(sid, {
        onSteer(steerMsgId) {
          notify('session/update', {
            sessionId: sid,
            update: {
              sessionUpdate: 'session_info_update',
              _meta: { kiro: { kind: 'steering_injected', messageId: `steer-${steerMsgId}` } },
            },
          });
          activeTurns.delete(sid);
          send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
          resolve();
        },
        onCancel() {
          activeTurns.delete(sid);
          send({ jsonrpc: '2.0', id, result: { stopReason: 'cancelled' } });
          resolve();
        },
      });
    });
    return;
  }

  if (text.includes('fail_turn')) {
    process.stderr.write('simulated backend crash detail\n');
    notify('session/update', {
      sessionId: sid,
      update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: 'Partial before failure' } },
    });
    send({
      jsonrpc: '2.0',
      id,
      error: { code: -32603, message: 'Internal error', data: 'Model quota exceeded' },
    });
    return;
  }

  // Default simple echo
  notify('session/update', {
    sessionId: sid,
    update: { sessionUpdate: 'agent_message_chunk', content: { type: 'text', text: `Echo: ${text}` } },
  });
  send({ jsonrpc: '2.0', id, result: { stopReason: 'end_turn' } });
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  const msg = JSON.parse(trimmed);

  // Response to a server-initiated request
  if (msg.id !== undefined && ('result' in msg || 'error' in msg)) {
    const p = serverPending.get(msg.id);
    if (p) {
      serverPending.delete(msg.id);
      p.resolve(msg);
    }
    return;
  }

  // Notification from client
  if (msg.id === undefined && msg.method) {
    logRpc({ method: msg.method, params: msg.params });
    if (msg.method === 'session/cancel') {
      const turn = activeTurns.get(msg.params?.sessionId);
      if (turn?.onCancel) turn.onCancel();
    }
    return;
  }

  // Request from client
  const { id, method, params } = msg;
  logRpc({ method, params });

  if (method === 'initialize') {
    send({
      jsonrpc: '2.0',
      id,
      result: {
        agentCapabilities: {
          _meta: {
            kiro: {
              extensionMethods: ['_kiro/session/compact'],
              checkpoints: true,
            },
          },
        },
      },
    });
    return;
  }

  if (method === 'session/new') {
    const sid = `sess-${process.pid}-${nextSessionNum++}`;
    const kiro = params?._meta?.kiro || {};
    const modelId = kiro.modelId || 'claude-sonnet-4';
    const effortLevel = kiro.effortLevel || null;
    const modeId = kiro.modeId || 'kiro-desk';
    sessions.set(sid, { cwd: params.cwd, modelId, effortLevel, modeId, messages: [], promptSeq: 0 });
    if (writeFiles) persistSession(sid, params.cwd, modelId, effortLevel, []);
    send({
      jsonrpc: '2.0',
      id,
      result: {
        sessionId: sid,
        modes: {
          currentModeId: modeId,
          availableModes: [{ id: 'kiro-desk', name: 'Kiro Desk' }, { id: 'coder', name: 'Coder' }],
        },
        configOptions: configOptionsFor(modelId, effortLevel),
      },
    });
    return;
  }

  if (method === 'session/fork') {
    const forkedId = `fork-${process.pid}-${nextSessionNum++}`;
    const src = sessions.get(params.sessionId);
    const messages = src ? [...src.messages] : [];
    // Simulate kiro starting a forked session on model 'auto' with no effort level!
    sessions.set(forkedId, { cwd: params.cwd, modelId: 'auto', effortLevel: null, modeId: 'kiro-desk', messages, promptSeq: messages.length, isFork: true });
    if (writeFiles) persistSession(forkedId, params.cwd, 'auto', null, messages);
    send({ jsonrpc: '2.0', id, result: { sessionId: forkedId } });
    return;
  }

  if (method === 'session/load') {
    const sid = params.sessionId;
    // Replay a history notification (must be gated out by replaying flag)
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: 'REPLAYED_SHOULD_NOT_EMIT' },
        _meta: { kiro: { replay: true } },
      },
    });
    const existing = sessions.get(sid);
    const modelId = existing?.isFork ? 'auto' : (params?._meta?.kiro?.modelId || existing?.modelId || 'claude-sonnet-4');
    const effortLevel = existing?.isFork ? null : (existing?.effortLevel || null);
    send({
      jsonrpc: '2.0',
      id,
      result: {
        sessionId: sid,
        modes: {
          currentModeId: existing?.modeId || 'kiro-desk',
          availableModes: [{ id: 'kiro-desk', name: 'Kiro Desk' }, { id: 'coder', name: 'Coder' }],
        },
        configOptions: configOptionsFor(modelId, effortLevel),
      },
    });
    return;
  }

  if (method === 'session/set_mode') {
    const s = sessions.get(params.sessionId);
    if (s) s.modeId = params.modeId;
    send({ jsonrpc: '2.0', id, result: {} });
    return;
  }

  if (method === 'session/set_config_option') {
    const s = sessions.get(params.sessionId);
    if (s) {
      if (params.configId === 'model') s.modelId = params.value;
      if (params.configId === 'effortLevel') s.effortLevel = params.value;
    }
    send({ jsonrpc: '2.0', id, result: {} });
    return;
  }

  if (method === '_session/steer') {
    send({ jsonrpc: '2.0', id, result: { queued: true, messageId: params.messageId } });
    const turn = activeTurns.get(params.sessionId);
    if (turn?.onSteer) {
      setTimeout(() => turn.onSteer(params.messageId), 10);
    }
    return;
  }

  if (method === '_session/steer/clear') {
    send({ jsonrpc: '2.0', id, result: {} });
    return;
  }

  if (method === '_kiro/checkpoint/revertMultiple') {
    send({ jsonrpc: '2.0', id, result: { success: true } });
    return;
  }

  if (method === 'session/prompt') {
    void handlePrompt(id, params);
    return;
  }

  send({ jsonrpc: '2.0', id, error: { code: -32601, message: `Unknown method: ${method}` } });
});

rl.on('close', () => {
  process.exit(0);
});
"#;

struct TestHarness {
    _tmp: TempDir,
    root: PathBuf,
    rpc_log: PathBuf,
    manager: SessionManager,
    db: Arc<Database>,
}

impl TestHarness {
    fn new(max_live_sessions: usize, buffer_capacity: usize, write_files: bool) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        let data_dir = root.join("data");
        let sessions_dir = root.join("sessions");
        let workspace = root.join("workspace");
        std::fs::create_dir_all(&data_dir).unwrap();
        std::fs::create_dir_all(&sessions_dir).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();

        let script_path = root.join("mock-acp.mjs");
        std::fs::write(&script_path, MOCK_ACP_SCRIPT).unwrap();
        let rpc_log = root.join("rpc.jsonl");

        let config = Config {
            host: "127.0.0.1".to_string(),
            port: 0,
            token: String::new(),
            kiro_bin: "node".to_string(),
            default_cwd: workspace.clone(),
            max_live_sessions,
            default_agent: "kiro-desk".to_string(),
            file_root: root.clone(),
            kiro_sessions_dir: sessions_dir.clone(),
            kiro_desk_data_dir: data_dir.clone(),
            web_dist: root.join("web"),
            max_upload_bytes: 1024 * 1024,
            config_file: root.join("config.json"),
        };

        let db = Arc::new(Database::open(&data_dir).expect("open db"));
        let spawn_config = KiroSpawnConfig {
            bin: "node".to_string(),
            args: vec![script_path.to_string_lossy().to_string()],
            env: vec![
                (
                    "MOCK_SESSIONS_DIR".to_string(),
                    sessions_dir.to_string_lossy().to_string(),
                ),
                (
                    "MOCK_RPC_LOG".to_string(),
                    rpc_log.to_string_lossy().to_string(),
                ),
                (
                    "MOCK_WRITE_FILES".to_string(),
                    if write_files { "1" } else { "0" }.to_string(),
                ),
            ],
        };

        let manager = SessionManager::with_options(
            config,
            Arc::clone(&db),
            SessionManagerOptions {
                spawn_config: Some(spawn_config),
                cancel_grace: Duration::from_secs(2),
                idle_process_timeout: Duration::from_secs(3600),
                idle_sweep_interval: Duration::ZERO,
                event_buffer_capacity: buffer_capacity,
                ..SessionManagerOptions::default()
            },
        );

        Self {
            _tmp: tmp,
            root,
            rpc_log,
            manager,
            db,
        }
    }

    fn read_rpc_log(&self) -> Vec<Value> {
        let Ok(raw) = std::fs::read_to_string(&self.rpc_log) else {
            return Vec::new();
        };
        raw.lines()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .collect()
    }
}

async fn wait_for<F>(deadline: Duration, mut cond: F)
where
    F: FnMut() -> bool,
{
    let start = Instant::now();
    while start.elapsed() < deadline {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
    panic!("condition not met within {deadline:?}");
}

async fn wait_for_event(
    rx: &mut tokio::sync::broadcast::Receiver<KiroDeskEvent>,
    deadline: Duration,
    mut pred: impl FnMut(&KiroDeskEvent) -> bool,
) -> KiroDeskEvent {
    let end = tokio::time::Instant::now() + deadline;
    loop {
        let remaining = end.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for event");
        match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(ev)) => {
                if pred(&ev) {
                    return ev;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => continue,
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                panic!("event channel closed while waiting");
            }
            Err(_) => panic!("timed out waiting for event"),
        }
    }
}

fn text_prompt(s: &str) -> Vec<PromptContentBlock> {
    vec![PromptContentBlock::Text {
        text: s.to_string(),
    }]
}

#[tokio::test]
async fn streaming_chunks_tools_metadata_unknown_request_and_turn_usage() {
    let h = TestHarness::new(4, 100, true);
    let mut notif_rx = h.manager.subscribe_notifications();

    let created = h
        .manager
        .create_chat(CreateChatOptions {
            model_id: Some("claude-sonnet-4".to_string()),
            effort_level: Some("medium".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    let chat_id = created.summary.chat_id.clone();

    // kiro_models should have been remembered from session/new configOptions.
    let models = h.db.list_kiro_models().unwrap();
    assert!(models.contains_key("claude-sonnet-4"));
    assert_eq!(
        models["claude-opus-4"].levels,
        vec!["low", "medium", "high"]
    );

    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    h.manager
        .run_prompt(&chat_id, text_prompt("stream_basic"), None, false)
        .await
        .unwrap();

    let ended = wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    match ended.payload {
        KiroDeskEventPayload::TurnEnded { stop_reason, stats } => {
            assert_eq!(stop_reason, "end_turn");
            let st = stats.expect("turn stats");
            assert_eq!(st.elapsed_ms, Some(1250));
            assert_eq!(st.credits, Some(0.75));
        }
        other => panic!("unexpected payload: {other:?}"),
    }

    // Verify full event stream contents in EventStore.
    let replay = store.get_since(0);
    assert!(!replay.gap);
    assert!(replay.events.iter().any(|e| matches!(
        &e.payload,
        KiroDeskEventPayload::SessionUpdate { update }
            if update["sessionUpdate"] == "agent_thought_chunk"
    )));
    assert!(replay.events.iter().any(|e| matches!(
        &e.payload,
        KiroDeskEventPayload::SessionUpdate { update }
            if update["sessionUpdate"] == "tool_call" && update["toolCallId"] == "tc-read-1"
    )));
    assert!(replay.events.iter().any(|e| matches!(
        &e.payload,
        KiroDeskEventPayload::SessionUpdate { update }
            if update["sessionUpdate"] == "tool_call_update" && update["status"] == "completed"
    )));

    // Verify unknown server request got -32601 Method not found.
    let rpc_log = h.read_rpc_log();
    let probe = rpc_log
        .iter()
        .find(|e| e["kind"] == "unknown_probe_response")
        .expect("unknown_probe_response logged");
    assert_eq!(probe["response"]["error"]["code"], -32601);

    // Verify ChatDetail / ChatSummary projection reflects title, context usage, and turn status.
    let detail = h.manager.get_detail(&chat_id).await.unwrap();
    assert_eq!(detail.summary.title, "Greeting Session");
    assert_eq!(detail.summary.liveness, SessionLiveness::Live);
    assert_eq!(detail.summary.last_turn_status, Some(LastTurnStatus::Ok));
    assert_eq!(detail.observability.context_usage_percentage, 33.5);
    assert!(detail.observability.context_breakdown.is_some());

    // Verify turn_usage persisted to SQLite.
    let analytics = h.manager.get_usage_analytics(Some(7)).unwrap();
    assert_eq!(analytics.totals.turns, 1);
    assert!((analytics.totals.credits - 0.75).abs() < 1e-6);

    // Verify ManagerNotification::TurnCompleted fired.
    let mut saw_completed = false;
    while let Ok(n) = notif_rx.try_recv() {
        if matches!(
            n,
            ManagerNotification::TurnCompleted {
                chat_id: ref cid,
                ..
            } if cid == &chat_id
        ) {
            saw_completed = true;
        }
    }
    assert!(saw_completed, "expected TurnCompleted notification");

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn event_store_cursor_replay_and_resync_when_ring_wraps() {
    // Small ring buffer of 5 events to force wrap during a single turn.
    let h = TestHarness::new(4, 5, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    h.manager
        .run_prompt(&chat_id, text_prompt("burst_events"), None, false)
        .await
        .unwrap();

    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    let head = store.head();
    let tail = store.tail();
    assert!(head >= 14, "expected >= 14 events, got {head}");
    assert_eq!(head - tail + 1, 5);

    // Reconnecting with a cursor inside the buffer replays missed events cleanly.
    let recent = store.get_since(head - 2);
    assert!(!recent.gap);
    assert_eq!(recent.events.len(), 2);
    assert_eq!(recent.events[0].seq, head - 1);
    assert_eq!(recent.events[1].seq, head);

    // Reconnecting with an evicted cursor triggers resync (`gap == true`).
    let stale = store.get_since(1);
    assert!(stale.gap);
    assert!(stale.events.is_empty());

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn permission_modes_auto_ask_shell_and_ask_all() {
    let h = TestHarness::new(4, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    // 1. Default `auto`: bash permission auto-approved with allow_once.
    h.manager
        .run_prompt(&chat_id, text_prompt("perm_bash"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    assert!(
        !store
            .get_since(0)
            .events
            .iter()
            .any(|e| matches!(e.payload, KiroDeskEventPayload::PermissionWaiting { .. }))
    );
    let log = h.read_rpc_log();
    let auto_res = log
        .iter()
        .find(|e| e["kind"] == "permission_result" && e["tool"] == "bash")
        .unwrap();
    assert_eq!(auto_res["result"]["outcome"]["outcome"], "selected");
    assert_eq!(auto_res["result"]["outcome"]["optionId"], "allow-opt");

    // 2. `ask_shell`: read_file is auto-approved, execute_bash is held for user approval.
    h.manager
        .set_permission_mode(&chat_id, PermissionMode::AskShell)
        .unwrap();

    // 2a. read_file auto-approved
    let cursor_before = store.head();
    h.manager
        .run_prompt(&chat_id, text_prompt("perm_read"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    assert!(
        !store
            .get_since(cursor_before)
            .events
            .iter()
            .any(|e| matches!(e.payload, KiroDeskEventPayload::PermissionWaiting { .. }))
    );

    // 2b. execute_bash held -> user allows
    let mut notif_rx = h.manager.subscribe_notifications();
    h.manager
        .run_prompt(&chat_id, text_prompt("perm_bash"), None, false)
        .await
        .unwrap();
    let perm_ev = wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::PermissionWaiting { .. })
    })
    .await;
    let req_id = match perm_ev.payload {
        KiroDeskEventPayload::PermissionWaiting { permission } => {
            assert!(permission.title.contains("execute_bash"));
            permission.request_id
        }
        _ => unreachable!(),
    };

    let detail = h.manager.get_detail(&chat_id).await.unwrap();
    assert_eq!(detail.summary.waiting_for, Some(WaitingFor::Permission));
    assert_eq!(
        detail
            .summary
            .pending_permission
            .as_ref()
            .map(|p| p.request_id.as_str()),
        Some(req_id.as_str())
    );
    assert!(notif_rx.try_recv().is_ok());

    assert!(
        h.manager
            .answer_permission(&chat_id, &req_id, Some("allow-opt".to_string()), false)
    );
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    // 3. `ask_all`: even read_file is held -> user denies/cancels it.
    h.manager
        .set_permission_mode(&chat_id, PermissionMode::AskAll)
        .unwrap();
    h.manager
        .run_prompt(&chat_id, text_prompt("perm_read"), None, false)
        .await
        .unwrap();
    let perm_ev2 = wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::PermissionWaiting { .. })
    })
    .await;
    let req_id2 = match perm_ev2.payload {
        KiroDeskEventPayload::PermissionWaiting { permission } => permission.request_id,
        _ => unreachable!(),
    };
    assert!(h.manager.answer_permission(&chat_id, &req_id2, None, true));
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    let log = h.read_rpc_log();
    let last_read = log
        .iter()
        .rev()
        .find(|e| e["kind"] == "permission_result" && e["tool"] == "read")
        .unwrap();
    assert_eq!(last_read["result"]["outcome"]["outcome"], "cancelled");

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn show_choice_elicitation_answers_cancels_and_declines_untracked() {
    let h = TestHarness::new(4, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    // 1. User answers held show_choice elicitation.
    h.manager
        .run_prompt(&chat_id, text_prompt("ask_choice"), None, false)
        .await
        .unwrap();

    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(
            &e.payload,
            KiroDeskEventPayload::ChoiceWaiting { tool_call_id } if tool_call_id == "tc-choice-1"
        )
    })
    .await;

    let detail = h.manager.get_detail(&chat_id).await.unwrap();
    assert_eq!(detail.summary.waiting_for, Some(WaitingFor::Choice));
    let pc = detail.summary.pending_choice.expect("pendingChoice");
    assert_eq!(pc.title, "Which framework?");
    assert_eq!(pc.options, vec!["Axum", "Actix"]);

    h.manager
        .answer_choice(&chat_id, "tc-choice-1", "Axum")
        .unwrap();

    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(
            &e.payload,
            KiroDeskEventPayload::TurnEnded { stop_reason, .. } if stop_reason == "end_turn"
        )
    })
    .await;

    let log = h.read_rpc_log();
    let el = log
        .iter()
        .find(|e| e["kind"] == "elicitation_result")
        .unwrap();
    assert_eq!(el["result"]["action"], "accept");
    assert_eq!(el["result"]["content"]["answer"], "Axum");

    // 2. Cancelling the turn aborts a held show_choice cleanly and persists Interrupted ending.
    h.manager
        .run_prompt(&chat_id, text_prompt("ask_choice"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::ChoiceWaiting { .. })
    })
    .await;

    h.manager.cancel(&chat_id);
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(
            &e.payload,
            KiroDeskEventPayload::TurnEnded { stop_reason, .. } if stop_reason == "cancelled"
        )
    })
    .await;

    let endings = h.db.turn_endings_by_chat(&chat_id).unwrap();
    assert_eq!(endings.len(), 1);
    assert_eq!(endings[0].kind, TurnEndingKind::Interrupted);

    // 3. Elicitation from a non-show_choice tool call is immediately declined.
    h.manager
        .run_prompt(
            &chat_id,
            text_prompt("decline_other_elicitation"),
            None,
            false,
        )
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    let log2 = h.read_rpc_log();
    let other = log2
        .iter()
        .find(|e| e["kind"] == "other_elicitation_result")
        .unwrap();
    assert_eq!(other["result"]["action"], "decline");

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn subagent_updates_are_isolated_from_parent_event_store() {
    let h = TestHarness::new(4, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    h.manager
        .run_prompt(&chat_id, text_prompt("run_subagent"), None, false)
        .await
        .unwrap();

    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    let events = store.get_since(0).events;
    // Subagent's own text and tool call MUST NOT appear in parent's EventStore.
    for ev in &events {
        if let KiroDeskEventPayload::SessionUpdate { update } = &ev.payload {
            let serialized = serde_json::to_string(update).unwrap();
            assert!(
                !serialized.contains("SECRET_SUBAGENT_TEXT"),
                "subagent message leaked into parent EventStore: {serialized}"
            );
            assert!(
                !serialized.contains("sub-tc-99"),
                "subagent tool call leaked into parent EventStore: {serialized}"
            );
        }
    }

    // SubagentsChanged events should have tracked Working ("Reading main.rs") -> Completed.
    let sub_events: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.payload {
            KiroDeskEventPayload::SubagentsChanged { subagents } => Some(subagents),
            _ => None,
        })
        .collect();
    assert!(
        sub_events.iter().any(|list| list.iter().any(|s| {
            s.session_id == "sub-42"
                && s.status == SubagentStatus::Working
                && s.activity.as_deref() == Some("Reading main.rs")
        })),
        "expected Working subagent with activity, got {sub_events:?}"
    );
    let final_subs = h.manager.get_subagents(&chat_id).unwrap();
    assert_eq!(final_subs.len(), 1);
    assert_eq!(final_subs[0].session_id, "sub-42");
    assert_eq!(final_subs[0].stage_name, "researcher");
    assert_eq!(final_subs[0].status, SubagentStatus::Completed);

    // Office snapshots never carry the subagent's own text either.
    let office_events: Vec<_> = events
        .iter()
        .filter_map(|e| match &e.payload {
            KiroDeskEventPayload::OfficeChanged { agents } => Some(agents),
            _ => None,
        })
        .collect();
    assert!(
        office_events.iter().any(|agents| agents.len() == 2
            && agents[1].id == "sub-42"
            && agents[1].status == OfficeAgentStatus::Completed),
        "expected completed subagent office snapshot, got {office_events:?}"
    );
    for agents in &office_events {
        let serialized = serde_json::to_string(agents).unwrap();
        assert!(
            !serialized.contains("SECRET_SUBAGENT_TEXT"),
            "subagent text leaked into OfficeChanged: {serialized}"
        );
    }

    // Live office snapshot while the process is alive.
    let live_office = h.manager.get_office(&chat_id).unwrap();
    assert!(live_office.live);
    assert_eq!(live_office.agents.len(), 2);
    assert_eq!(live_office.agents[0].id, "main");
    assert_eq!(live_office.agents[1].id, "sub-42");
    assert_eq!(live_office.agents[1].status, OfficeAgentStatus::Completed);

    h.manager.dispose_all_and_wait().await;

    // Dormant office snapshot after the process is gone.
    let dormant = h.manager.get_office(&chat_id).unwrap();
    assert!(!dormant.live);
    assert_eq!(dormant.agents.len(), 1);
    let main = &dormant.agents[0];
    assert_eq!(main.id, "main");
    assert_eq!(main.role, OfficeRole::Main);
    assert_eq!(main.status, OfficeAgentStatus::Completed);
    assert_eq!(main.activity, None);
}

#[tokio::test]
async fn office_changed_dedupes_chunks_replays_and_tracks_tools_and_modes() {
    let h = TestHarness::new(4, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    // Mode changes rename the main agent and record an office snapshot.
    let before_mode = store.head();
    h.manager.set_mode(&chat_id, "coder").await.unwrap();
    let mode_events = store.get_since(before_mode).events;
    assert!(
        mode_events.iter().any(|e| matches!(
            &e.payload,
            KiroDeskEventPayload::OfficeChanged { agents }
                if agents[0].name == "Coder"
        )),
        "mode change snapshot: {mode_events:?}"
    );

    // Twelve same-kind message chunks yield a single Replying office snapshot.
    let before = store.head();
    h.manager
        .run_prompt(&chat_id, text_prompt("burst_events"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    wait_for(Duration::from_secs(5), || {
        store.get_since(before).events.iter().any(|e| {
            matches!(
                &e.payload,
                KiroDeskEventPayload::OfficeChanged { agents }
                    if agents[0].status == OfficeAgentStatus::Completed
            )
        })
    })
    .await;
    let events = store.get_since(before).events;
    let office: Vec<(u64, Vec<OfficeAgent>)> = events
        .iter()
        .filter_map(|e| match &e.payload {
            KiroDeskEventPayload::OfficeChanged { agents } => Some((e.seq, agents.clone())),
            _ => None,
        })
        .collect();
    let replying: Vec<_> = office
        .iter()
        .filter(|(_, agents)| {
            agents[0]
                .activity
                .as_ref()
                .is_some_and(|a| a.kind == ActivityKind::Replying)
        })
        .collect();
    assert_eq!(
        replying.len(),
        1,
        "12 message chunks must produce one Replying snapshot: {office:?}"
    );
    assert_eq!(
        office.last().unwrap().1[0].status,
        OfficeAgentStatus::Completed
    );

    // OfficeChanged is replayable by cursor and serializes camelCase.
    let (replying_seq, _) = replying[0];
    let replay = store.get_since(*replying_seq - 1);
    assert!(!replay.gap);
    let first = replay.events.first().expect("replayed office event");
    assert_eq!(first.seq, *replying_seq);
    let payload = serde_json::to_value(&first.payload).unwrap();
    assert_eq!(payload["kind"], "office_changed");
    assert_eq!(payload["agents"][0]["id"], "main");
    assert_eq!(payload["agents"][0]["role"], "main");
    assert_eq!(payload["agents"][0]["activity"]["kind"], "replying");
    assert!(payload["agents"][0]["createdAt"].is_string());

    // Tool calls classify into a snapshot with the reading kind/label.
    let before = store.head();
    h.manager
        .run_prompt(&chat_id, text_prompt("stream_basic"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    wait_for(Duration::from_secs(5), || {
        store.get_since(before).events.iter().any(|e| {
            matches!(
                &e.payload,
                KiroDeskEventPayload::OfficeChanged { agents }
                    if agents[0].status == OfficeAgentStatus::Completed
            )
        })
    })
    .await;
    let office: Vec<Vec<OfficeAgent>> = store
        .get_since(before)
        .events
        .iter()
        .filter_map(|e| match &e.payload {
            KiroDeskEventPayload::OfficeChanged { agents } => Some(agents.clone()),
            _ => None,
        })
        .collect();
    assert!(
        office.iter().any(|agents| {
            agents[0].activity.as_ref().is_some_and(|a| {
                a.kind == ActivityKind::Reading
                    && a.label == "Reading files"
                    && a.tool_call_id.as_deref() == Some("tc-read-1")
            })
        }),
        "expected reading snapshot, got {office:?}"
    );
    assert!(
        office.iter().any(|agents| {
            agents[0]
                .activity
                .as_ref()
                .is_some_and(|a| a.kind == ActivityKind::Replying)
        }),
        "expected replying snapshot, got {office:?}"
    );

    // Permission waits surface as office snapshots and clear after settling.
    h.manager
        .set_permission_mode(&chat_id, PermissionMode::AskShell)
        .unwrap();
    let before = store.head();
    h.manager
        .run_prompt(&chat_id, text_prompt("perm_bash"), None, false)
        .await
        .unwrap();
    let waiting = wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::PermissionWaiting { .. })
    })
    .await;
    let KiroDeskEventPayload::PermissionWaiting { permission } = waiting.payload else {
        unreachable!();
    };
    h.manager.answer_permission(
        &chat_id,
        &permission.request_id,
        Some("allow-opt".to_string()),
        false,
    );
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    wait_for(Duration::from_secs(5), || {
        store.get_since(before).events.iter().any(|e| {
            matches!(
                &e.payload,
                KiroDeskEventPayload::OfficeChanged { agents }
                    if agents[0].status == OfficeAgentStatus::Completed
            )
        })
    })
    .await;
    let office: Vec<Vec<OfficeAgent>> = store
        .get_since(before)
        .events
        .iter()
        .filter_map(|e| match &e.payload {
            KiroDeskEventPayload::OfficeChanged { agents } => Some(agents.clone()),
            _ => None,
        })
        .collect();
    assert!(
        office.iter().any(|agents| {
            agents[0].activity.as_ref().is_some_and(|a| {
                a.kind == ActivityKind::WaitingPermission && a.label == "Waiting for your approval"
            })
        }),
        "expected waiting-permission snapshot, got {office:?}"
    );
    assert!(
        office.last().unwrap()[0].status == OfficeAgentStatus::Completed,
        "permission settled and turn completed: {office:?}"
    );

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn branch_and_rewind_fork_load_and_reapply_model_and_effort() {
    let h = TestHarness::new(6, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions {
            agent_id: Some("kiro-desk".to_string()),
            model_id: Some("claude-opus-4".to_string()),
            effort_level: Some("high".to_string()),
            ..Default::default()
        })
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    // Send 2 prompts so messages.jsonl has msg-1 and msg-2.
    for prompt in ["first turn", "second turn"] {
        h.manager
            .run_prompt(&chat_id, text_prompt(prompt), None, false)
            .await
            .unwrap();
        wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
            matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
        })
        .await;
    }

    // 1. Branch at msg-1
    let rpc_count_before_branch = h.read_rpc_log().len();
    let branched = h.manager.branch_chat(&chat_id, "msg-1").await.unwrap();
    assert_eq!(
        branched.summary.parent_chat_id.as_deref(),
        Some(chat_id.as_str())
    );
    assert_eq!(
        branched.summary.branched_from_message_id.as_deref(),
        Some("msg-1")
    );
    assert_eq!(branched.summary.model_id.as_deref(), Some("claude-opus-4"));
    assert_eq!(branched.summary.effort_level.as_deref(), Some("high"));

    let branch_rpcs: Vec<Value> = h
        .read_rpc_log()
        .into_iter()
        .skip(rpc_count_before_branch)
        .collect();
    let methods: Vec<&str> = branch_rpcs
        .iter()
        .filter_map(|v| v["method"].as_str())
        .collect();
    assert!(methods.contains(&"session/fork"), "methods: {methods:?}");
    assert!(methods.contains(&"session/load"), "methods: {methods:?}");
    let fork_call = branch_rpcs
        .iter()
        .find(|v| v["method"] == "session/fork")
        .unwrap();
    assert_eq!(fork_call["params"]["_meta"]["kiro"]["messageId"], "msg-1");
    assert!(branch_rpcs.iter().any(|v| {
        v["method"] == "session/set_config_option"
            && v["params"]["configId"] == "model"
            && v["params"]["value"] == "claude-opus-4"
    }));
    assert!(branch_rpcs.iter().any(|v| {
        v["method"] == "session/set_config_option"
            && v["params"]["configId"] == "effortLevel"
            && v["params"]["value"] == "high"
    }));

    // Replayed notifications during session/load must NOT leak into branch EventStore.
    let branch_store = h.manager.get_store(&branched.summary.chat_id).unwrap();
    assert!(!branch_store.get_since(0).events.iter().any(|e| matches!(
        &e.payload,
        KiroDeskEventPayload::SessionUpdate { update }
            if update.to_string().contains("REPLAYED_SHOULD_NOT_EMIT")
    )));

    // 2. Rewind original chat to before msg-2 (forks up to msg-1 and re-applies model + effort).
    let rpc_count_before_rewind = h.read_rpc_log().len();
    let rewound = h.manager.rewind_chat(&chat_id, "msg-2").await.unwrap();
    assert_eq!(rewound.summary.model_id.as_deref(), Some("claude-opus-4"));
    assert_eq!(rewound.summary.effort_level.as_deref(), Some("high"));

    let rewind_rpcs: Vec<Value> = h
        .read_rpc_log()
        .into_iter()
        .skip(rpc_count_before_rewind)
        .collect();
    let rewind_fork = rewind_rpcs
        .iter()
        .find(|v| v["method"] == "session/fork")
        .expect("rewind should call session/fork");
    assert_eq!(rewind_fork["params"]["_meta"]["kiro"]["messageId"], "msg-1");
    assert!(rewind_rpcs.iter().any(|v| {
        v["method"] == "session/set_config_option"
            && v["params"]["configId"] == "model"
            && v["params"]["value"] == "claude-opus-4"
    }));
    assert!(rewind_rpcs.iter().any(|v| {
        v["method"] == "session/set_config_option"
            && v["params"]["configId"] == "effortLevel"
            && v["params"]["value"] == "high"
    }));

    assert!(
        store
            .get_since(0)
            .events
            .iter()
            .any(|e| matches!(e.payload, KiroDeskEventPayload::HistoryReplaced))
    );

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn checkpoint_revert_reload_guard_steer_and_failed_turn_recording() {
    // 1. Test is_loadable guard on reload_chat when kiro has not saved session files yet.
    let h_nofiles = TestHarness::new(4, 100, false);
    let unsaved = h_nofiles
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let reload_err = h_nofiles
        .manager
        .reload_chat(&unsaved.summary.chat_id)
        .await
        .unwrap_err();
    assert!(matches!(reload_err, SessionError::Conflict(_)));
    h_nofiles.manager.dispose_all_and_wait().await;

    // 2. Test steer injection, failed turn persistence, checkpoint revert, and reload.
    let h = TestHarness::new(4, 100, true);
    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut ev_rx = store.subscribe();

    // Steer into a running turn.
    h.manager
        .run_prompt(&chat_id, text_prompt("hold_turn"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::SessionUpdate { .. })
    })
    .await;

    h.manager
        .steer(&chat_id, "please hurry", Some("client-42".to_string()))
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(
            &e.payload,
            KiroDeskEventPayload::SteerInjected { text, client_id }
                if text == "please hurry" && client_id.as_deref() == Some("client-42")
        )
    })
    .await;
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    // Failed turn records TurnError + TurnEnding in SQLite with stderr tail.
    h.manager
        .run_prompt(&chat_id, text_prompt("fail_turn"), None, false)
        .await
        .unwrap();
    let err_ev = wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnError { .. })
    })
    .await;
    if let KiroDeskEventPayload::TurnError { message } = err_ev.payload {
        assert!(message.contains("Model quota exceeded"));
    }
    wait_for(Duration::from_secs(2), || {
        !h.db.turn_endings_by_chat(&chat_id).unwrap().is_empty()
    })
    .await;
    let endings = h.db.turn_endings_by_chat(&chat_id).unwrap();
    assert_eq!(endings[0].kind, TurnEndingKind::Failed);

    // Reload succeeds because session file exists on disk.
    let reloaded = h.manager.reload_chat(&chat_id).await.unwrap();
    assert_eq!(reloaded.summary.liveness, SessionLiveness::Live);

    // Checkpoint revert emits HistoryReplaced.
    let cursor = store.head();
    let _ = h
        .manager
        .revert_to_checkpoint(&chat_id, "msg-1")
        .await
        .unwrap();
    assert!(
        store
            .get_since(cursor)
            .events
            .iter()
            .any(|e| matches!(e.payload, KiroDeskEventPayload::HistoryReplaced))
    );

    h.manager.dispose_all_and_wait().await;
}

#[tokio::test]
async fn lru_eviction_never_evicts_active_turn_and_dispose_all_cleans_up() {
    let h = TestHarness::new(2, 100, true);

    // Chat 1 (oldest) starts a running turn so it MUST NOT be evicted.
    let c1 = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat1 = c1.summary.chat_id;
    let store1 = h.manager.get_store(&chat1).unwrap();
    let mut rx1 = store1.subscribe();

    h.manager
        .run_prompt(&chat1, text_prompt("hold_turn"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut rx1, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::SessionUpdate { .. })
    })
    .await;

    // Chat 2 is newer, but idle.
    tokio::time::sleep(Duration::from_millis(20)).await;
    let c2 = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat2 = c2.summary.chat_id;
    assert_eq!(h.manager.live_count(), 2);

    // Creating Chat 3 exceeds max_live_sessions=2: Chat 2 (idle) MUST be evicted, NOT Chat 1 (running)!
    let c3 = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat3 = c3.summary.chat_id;

    assert_eq!(h.manager.live_count(), 2);
    let d1 = h.manager.get_detail(&chat1).await.unwrap();
    let d2 = h.manager.get_detail(&chat2).await.unwrap();
    let d3 = h.manager.get_detail(&chat3).await.unwrap();
    assert_eq!(d1.summary.liveness, SessionLiveness::Live);
    assert!(d1.summary.running);
    assert_eq!(d2.summary.liveness, SessionLiveness::Dormant);
    assert_eq!(d3.summary.liveness, SessionLiveness::Live);

    // Cancel Chat 1 and verify dispose_all_and_wait shuts everything down cleanly.
    h.manager.cancel(&chat1);
    wait_for_event(&mut rx1, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    // Chat 2 was dormant; deleteChat and rename/pin work cleanly.
    h.manager.rename_chat(&chat3, "Final Chat").unwrap();
    h.manager.pin_chat(&chat3, true).unwrap();
    let d3_updated = h.manager.get_detail(&chat3).await.unwrap();
    assert_eq!(d3_updated.summary.title, "Final Chat");
    assert!(d3_updated.summary.pinned);

    // Verify no files leaked outside temp root.
    assert!(Path::new(&d3_updated.summary.cwd).starts_with(&h.root));

    h.manager.dispose_all_and_wait().await;
    assert_eq!(h.manager.live_count(), 0);
}

#[tokio::test]
async fn idle_sweep_keeps_a_session_with_a_running_background_job() {
    let h = TestHarness::new(2, 100, true);
    let chat = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = chat.summary.chat_id;
    let store = h.manager.get_store(&chat_id).unwrap();
    let mut rx = store.subscribe();

    h.manager
        .run_prompt(&chat_id, text_prompt("bg_job_start"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    // The turn is over but the job still runs: the sweep must leave the process alone.
    h.manager.stop_idle_processes(i64::MAX / 2);
    let d = h.manager.get_detail(&chat_id).await.unwrap();
    assert_eq!(d.summary.liveness, SessionLiveness::Live);

    h.manager
        .run_prompt(&chat_id, text_prompt("bg_job_end"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;

    // The job ended, so the session is idle again and the sweep stops it.
    h.manager.stop_idle_processes(i64::MAX / 2);
    let d = h.manager.get_detail(&chat_id).await.unwrap();
    assert_eq!(d.summary.liveness, SessionLiveness::Dormant);

    h.manager.dispose_all_and_wait().await;
}

async fn wait_for_office<F>(
    hub: &OfficeHub,
    deadline: Duration,
    mut pred: F,
) -> OfficeSessionsResponse
where
    F: FnMut(&OfficeSessionsResponse) -> bool,
{
    let end = Instant::now() + deadline;
    loop {
        let snapshot = hub.snapshot();
        if pred(&snapshot) {
            return snapshot;
        }
        assert!(
            Instant::now() < end,
            "timed out waiting for office snapshot; latest: {snapshot:?}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

#[tokio::test]
async fn office_hub_tracks_live_session_activity_and_removes_on_process_exit() {
    let h = TestHarness::new(4, 100, true);
    let hub = h.manager.office_hub();

    let created = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = created.summary.chat_id.clone();

    let present = wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().any(|v| v.chat_id == chat_id)
    })
    .await;
    let view = present
        .sessions
        .iter()
        .find(|v| v.chat_id == chat_id)
        .unwrap();
    assert!(!view.running);
    assert!(view.title.as_deref().is_some_and(|t| !t.is_empty()));
    assert!(view.waiting_for.is_none());
    assert_eq!(view.agents.len(), 1);
    assert_eq!(view.agents[0].id, "main");
    assert_eq!(view.agents[0].role, OfficeRole::Main);

    let (_initial, mut rx) = hub.subscribe_with_snapshot();
    h.manager
        .run_prompt(&chat_id, text_prompt("run_subagent"), None, false)
        .await
        .unwrap();

    let mut saw_running = false;
    let mut saw_subagent = false;
    let end = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let remaining = end.saturating_duration_since(tokio::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for office updates");
        let snapshot = match tokio::time::timeout(remaining, rx.recv()).await {
            Ok(Ok(snapshot)) => snapshot,
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => hub.snapshot(),
            Ok(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                panic!("office hub channel closed")
            }
            Err(_) => panic!("timed out waiting for office update"),
        };
        let serialized = serde_json::to_string(&snapshot).unwrap();
        assert!(
            !serialized.contains("SECRET_SUBAGENT_TEXT"),
            "office snapshot leaked subagent content"
        );
        let Some(view) = snapshot.sessions.iter().find(|v| v.chat_id == chat_id) else {
            continue;
        };
        saw_running |= view.running;
        saw_subagent |= view.agents.iter().any(|a| a.role == OfficeRole::Subagent);
        if saw_running
            && saw_subagent
            && !view.running
            && view
                .agents
                .iter()
                .all(|a| a.status == OfficeAgentStatus::Completed)
        {
            break;
        }
    }
    assert!(saw_running, "expected a running office snapshot");
    assert!(saw_subagent, "expected a subagent in the office snapshot");

    h.manager.dispose_all_and_wait().await;
    wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().all(|v| v.chat_id != chat_id)
    })
    .await;
    assert!(hub.snapshot().sessions.is_empty());
}

#[tokio::test]
async fn office_hub_excludes_ephemeral_chats_and_removes_on_idle_stop_and_delete() {
    let h = TestHarness::new(4, 100, true);
    let hub = h.manager.office_hub();

    // Ephemeral chats (and their activity) never enter the shared office.
    let ephemeral = h
        .manager
        .create_chat(CreateChatOptions {
            ephemeral: true,
            ..CreateChatOptions::default()
        })
        .await
        .unwrap();
    let ephemeral_id = ephemeral.summary.chat_id.clone();
    assert!(
        hub.snapshot().sessions.is_empty(),
        "ephemeral chat must not enter the hub"
    );

    let store = h.manager.get_store(&ephemeral_id).unwrap();
    let mut ev_rx = store.subscribe();
    h.manager
        .run_prompt(&ephemeral_id, text_prompt("burst_events"), None, false)
        .await
        .unwrap();
    wait_for_event(&mut ev_rx, Duration::from_secs(5), |e| {
        matches!(e.payload, KiroDeskEventPayload::TurnEnded { .. })
    })
    .await;
    assert!(
        hub.snapshot().sessions.is_empty(),
        "ephemeral chat updates must not enter the hub"
    );

    // A live chat is in the hub and leaves it when its idle process is stopped.
    let chat = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat_id = chat.summary.chat_id.clone();
    wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().any(|v| v.chat_id == chat_id)
    })
    .await;

    h.manager.stop_idle_processes(i64::MAX / 2);
    wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().all(|v| v.chat_id != chat_id)
    })
    .await;

    // Deleting a live chat also removes it from the hub.
    let chat2 = h
        .manager
        .create_chat(CreateChatOptions::default())
        .await
        .unwrap();
    let chat2_id = chat2.summary.chat_id.clone();
    wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().any(|v| v.chat_id == chat2_id)
    })
    .await;
    h.manager.delete_chat(&chat2_id).await.unwrap();
    wait_for_office(hub, Duration::from_secs(5), |s| {
        s.sessions.iter().all(|v| v.chat_id != chat2_id)
    })
    .await;
    assert!(hub.snapshot().sessions.is_empty());
}
