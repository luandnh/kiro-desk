//! Real-TCP WebSocket gateway and `notify` DirWatchers integration tests
//! using `axum::serve` and `tokio-tungstenite`.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use kiro_desk_core::config::Config;
use kiro_desk_core::db::Database;
use kiro_desk_server::acp::KiroSpawnConfig;
use kiro_desk_server::session::{CreateChatOptions, SessionManagerOptions};
use kiro_desk_server::{AppState, build_router};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::net::TcpListener;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMsg;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;

const STREAM_MOCK_ACP: &str = r#"
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const sessionsDir = process.env.MOCK_SESSIONS_DIR;
let nextNum = 1;

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\n');
}

function notify(method, params) {
  send({ jsonrpc: '2.0', method, params });
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  const msg = JSON.parse(line);
  if (msg.method === 'initialize') {
    send({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: 1, agentCapabilities: {} } });
  } else if (msg.method === 'session/new') {
    const sid = `sess_ws_${nextNum++}`;
    const cwd = msg.params.cwd;
    if (sessionsDir) {
      const dir = path.join(sessionsDir, 'ws-test', sid);
      fs.mkdirSync(dir, { recursive: true });
      const now = new Date().toISOString();
      fs.writeFileSync(
        path.join(dir, 'session.json'),
        JSON.stringify({
          id: sid,
          title: 'WS Chat',
          agentMode: 'kiro-desk',
          modelId: 'claude-sonnet-4',
          workspacePaths: [cwd],
          createdAt: now,
          lastModifiedAt: now,
        }),
      );
      fs.writeFileSync(path.join(dir, 'messages.jsonl'), '');
    }
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        sessionId: sid,
        modes: {
          currentModeId: 'kiro-desk',
          availableModes: [{ id: 'kiro-desk', name: 'Kiro Desk' }],
        },
        configOptions: [],
      },
    });
  } else if (msg.method === 'session/prompt') {
    const sid = msg.params.sessionId;
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: 'Hello ' },
      },
    });
    notify('session/update', {
      sessionId: sid,
      update: {
        sessionUpdate: 'agent_message_chunk',
        content: { type: 'text', text: 'from WS!' },
      },
    });
    send({ jsonrpc: '2.0', id: msg.id, result: { stopReason: 'end_turn' } });
  } else if (msg.id !== undefined) {
    send({ jsonrpc: '2.0', id: msg.id, result: {} });
  }
});
"#;

struct WsTestServer {
    _tmp: TempDir,
    addr: SocketAddr,
    workspace_dir: PathBuf,
    state: Arc<AppState>,
    shutdown_tx: Option<tokio::sync::oneshot::Sender<()>>,
}

impl WsTestServer {
    async fn start(token: &str) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let root = tmp.path();
        let file_root = root.join("file_root");
        let workspace_dir = file_root.join("ws");
        let data_dir = root.join("data");
        let sessions_dir = root.join("kiro_home").join("sessions");

        for d in [&file_root, &workspace_dir, &data_dir, &sessions_dir] {
            std::fs::create_dir_all(d).expect("mkdir");
        }

        let script = root.join("mock_ws_acp.mjs");
        std::fs::write(&script, STREAM_MOCK_ACP).expect("write mock script");

        let config = Config {
            host: "127.0.0.1".to_string(),
            port: 0,
            token: token.to_string(),
            kiro_bin: "nonexistent-kiro".to_string(),
            default_cwd: workspace_dir.clone(),
            max_live_sessions: 4,
            default_agent: "kiro-desk".to_string(),
            file_root,
            kiro_sessions_dir: sessions_dir.clone(),
            kiro_desk_data_dir: data_dir.clone(),
            web_dist: root.join("no-web-dist"),
            max_upload_bytes: 1024 * 1024,
            config_file: data_dir.join("config.json"),
        };

        let db = Arc::new(Database::open(&data_dir).expect("open db"));
        let spawn = KiroSpawnConfig {
            bin: "node".to_string(),
            args: vec![script.to_string_lossy().into_owned()],
            env: vec![(
                "MOCK_SESSIONS_DIR".to_string(),
                sessions_dir.to_string_lossy().into_owned(),
            )],
        };
        let opts = SessionManagerOptions {
            spawn_config: Some(spawn),
            ..SessionManagerOptions::default()
        };

        let mut raw_state = AppState::with_manager_options(config, db, opts);
        raw_state.ws_debounce_ms = 50;
        let state = Arc::new(raw_state);
        let app = build_router(Arc::clone(&state));

        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr");
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();

        tokio::spawn(async move {
            let _ = axum::serve(
                listener,
                app.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(async move {
                let _ = shutdown_rx.await;
            })
            .await;
        });

        Self {
            _tmp: tmp,
            addr,
            workspace_dir,
            state,
            shutdown_tx: Some(shutdown_tx),
        }
    }

    async fn create_chat(&self) -> String {
        let detail = self
            .state
            .manager
            .create_chat(CreateChatOptions {
                cwd: Some(self.workspace_dir.to_string_lossy().into_owned()),
                ..CreateChatOptions::default()
            })
            .await
            .expect("create chat");
        detail.summary.chat_id
    }

    fn ws_url(&self, path_and_query: &str) -> String {
        format!("ws://{}{path_and_query}", self.addr)
    }
}

impl Drop for WsTestServer {
    fn drop(&mut self) {
        self.state.manager.dispose_all();
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
    }
}

async fn next_json(
    stream: &mut tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >,
) -> Value {
    let deadline = Duration::from_secs(5);
    loop {
        let msg = tokio::time::timeout(deadline, stream.next())
            .await
            .expect("timed out waiting for WS message")
            .expect("WS stream ended")
            .expect("WS error");
        if let WsMsg::Text(text) = msg {
            return serde_json::from_str(&text).expect("valid JSON");
        }
    }
}

#[tokio::test]
async fn unauthorized_ws_closes_with_1008_policy_violation() {
    let srv = WsTestServer::start("secret-ws-token").await;
    let chat_id = srv.create_chat().await;

    for path in [
        format!("/ws?chatId={chat_id}&cursor=0"),
        format!("/ws/chats/{chat_id}?after=0"),
    ] {
        let (mut ws, _) = connect_async(srv.ws_url(&path))
            .await
            .expect("connect unauthorized ws");

        let mut saw_error = false;
        let mut close_code = None;
        for _ in 0..5 {
            match tokio::time::timeout(Duration::from_secs(3), ws.next()).await {
                Ok(Some(Ok(WsMsg::Text(text)))) => {
                    let v: Value = serde_json::from_str(&text).unwrap();
                    if v["type"] == "error" && v["message"] == "Unauthorized" {
                        saw_error = true;
                    }
                }
                Ok(Some(Ok(WsMsg::Close(frame)))) => {
                    close_code = frame.map(|f| f.code);
                    break;
                }
                _ => break,
            }
        }
        assert!(saw_error, "expected Unauthorized error frame for {path}");
        assert_eq!(
            close_code,
            Some(CloseCode::Policy),
            "expected close code 1008 for {path}"
        );
    }
}

#[tokio::test]
async fn authenticated_ws_ping_pong_watch_paths_streaming_replay_and_resync() {
    let srv = WsTestServer::start("secret-ws-token").await;
    let chat_id = srv.create_chat().await;
    let cookie = srv
        .state
        .mint_local_session_cookie(Some("WS-Test/1.0"))
        .expect("mint cookie")
        .cookie_header;

    // 1. Connect to `/ws?chatId=...&cursor=0` with valid session cookie
    let mut req = srv
        .ws_url(&format!("/ws?chatId={chat_id}&cursor=0"))
        .into_client_request()
        .unwrap();
    req.headers_mut().insert("Cookie", cookie.parse().unwrap());
    let (mut ws, _) = connect_async(req).await.expect("connect authed ws");

    // Expect replay_complete
    let first = next_json(&mut ws).await;
    assert_eq!(first["type"], "replay_complete");

    // 2. Ping -> Pong
    ws.send(WsMsg::Text(json!({ "type": "ping" }).to_string().into()))
        .await
        .unwrap();
    let pong = next_json(&mut ws).await;
    assert_eq!(pong["type"], "pong");

    // 3. watch_paths -> emits fs_changed on file creation inside workspace
    ws.send(WsMsg::Text(
        json!({ "type": "watch_paths", "paths": ["", "../escape"] })
            .to_string()
            .into(),
    ))
    .await
    .unwrap();
    // Give the watcher task a brief moment to register the OS watch before writing.
    tokio::time::sleep(Duration::from_millis(100)).await;
    std::fs::write(srv.workspace_dir.join("watched_new.txt"), "hello notify").unwrap();

    let mut saw_fs_changed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while tokio::time::Instant::now() < deadline {
        if let Ok(Some(Ok(WsMsg::Text(text)))) =
            tokio::time::timeout(Duration::from_millis(500), ws.next()).await
        {
            let v: Value = serde_json::from_str(&text).unwrap();
            if v["type"] == "fs_changed" && v["path"] == "" {
                saw_fs_changed = true;
                break;
            }
        }
    }
    assert!(saw_fs_changed, "expected fs_changed for watched root dir");

    // 4. Send prompt and observe streamed events + ack
    ws.send(WsMsg::Text(
        json!({
            "type": "prompt",
            "content": [{ "type": "text", "text": "say hello" }]
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    let mut seqs = Vec::new();
    let mut text_chunks = String::new();
    let mut saw_turn_ended = false;
    let mut saw_ack = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while (!saw_turn_ended || !saw_ack) && tokio::time::Instant::now() < deadline {
        let v = next_json(&mut ws).await;
        match v["type"].as_str() {
            Some("event") => {
                let seq = v["event"]["seq"].as_u64().unwrap();
                seqs.push(seq);
                let payload = &v["event"]["payload"];
                match payload["kind"].as_str() {
                    Some("session_update") => {
                        if let Some(t) = payload["update"]["content"]["text"].as_str() {
                            text_chunks.push_str(t);
                        }
                    }
                    Some("turn_ended") => saw_turn_ended = true,
                    _ => {}
                }
            }
            Some("ack") if v["action"] == "prompt" => {
                assert_eq!(v["ok"], true);
                saw_ack = true;
            }
            _ => {}
        }
    }
    assert!(saw_turn_ended);
    assert!(saw_ack);
    assert_eq!(text_chunks, "Hello from WS!");
    assert!(seqs.len() >= 3);
    let _ = ws.close(None).await;

    // 5. Reconnect on `/ws/chats/{id}?after=<first_seq>` -> replays strictly after cursor
    let mid_cursor = seqs[0];
    let mut req2 = srv
        .ws_url(&format!("/ws/chats/{chat_id}?after={mid_cursor}"))
        .into_client_request()
        .unwrap();
    req2.headers_mut().insert("Cookie", cookie.parse().unwrap());
    let (mut ws2, _) = connect_async(req2).await.expect("connect replay ws");

    let mut replayed_seqs = Vec::new();
    loop {
        let v = next_json(&mut ws2).await;
        if v["type"] == "event" {
            replayed_seqs.push(v["event"]["seq"].as_u64().unwrap());
        } else if v["type"] == "replay_complete" {
            break;
        }
    }
    assert!(
        replayed_seqs.iter().all(|&s| s > mid_cursor),
        "replayed seqs must be > {mid_cursor}, got {replayed_seqs:?}"
    );
    assert_eq!(replayed_seqs.last(), seqs.last());
    let _ = ws2.close(None).await;

    // 6. Stale cursor (> head) triggers `resync` + `replay_complete`
    let mut req3 = srv
        .ws_url(&format!("/ws?chatId={chat_id}&cursor=99999"))
        .into_client_request()
        .unwrap();
    req3.headers_mut().insert("Cookie", cookie.parse().unwrap());
    let (mut ws3, _) = connect_async(req3).await.expect("connect resync ws");
    let resync = next_json(&mut ws3).await;
    assert_eq!(resync["type"], "resync");
    let rc = next_json(&mut ws3).await;
    assert_eq!(rc["type"], "replay_complete");
    let _ = ws3.close(None).await;
}
