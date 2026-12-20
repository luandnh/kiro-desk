// End-to-end contract parity suite against the compiled Rust `kiro-desk` binary.
// Auto-skips cleanly if `cargo` is not installed so Node-only environments still pass `npm test`.

import { describe, it, before, after } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync, type ChildProcess } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { WebSocket } from 'ws';

const REPO_ROOT = path.resolve(import.meta.dirname, '..');
const BIN_NAME = process.platform === 'win32' ? 'kiro-desk.exe' : 'kiro-desk';
const BIN_PATH = path.join(REPO_ROOT, 'target', 'debug', BIN_NAME);

const skipParity = process.env.KIRO_DESK_SKIP_RUST_PARITY === '1';
const hasCargo =
  !skipParity && spawnSync('cargo', ['--version'], { stdio: 'ignore' }).status === 0;

/** Mock `kiro-cli` executable supporting `--version` and `acp --agent-engine v3`. */
const MOCK_KIRO_CLI_SCRIPT = `#!/usr/bin/env node
import fs from 'node:fs';
import path from 'node:path';
import readline from 'node:readline';

const args = process.argv.slice(2);
if (args.includes('--version')) {
  process.stdout.write('kiro-cli 3.2.0\\n');
  process.exit(0);
}
if (args.includes('--list-models') || args[0] === 'agent') {
  process.stdout.write('\\n');
  process.exit(0);
}

const sessionsDir = process.env.KIRO_DESK_KIRO_SESSIONS_DIR;
let nextNum = 1;

function send(obj) {
  process.stdout.write(JSON.stringify(obj) + '\\n');
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on('line', (line) => {
  if (!line.trim()) return;
  let msg;
  try {
    msg = JSON.parse(line);
  } catch {
    return;
  }

  if (msg.method === 'initialize') {
    send({ jsonrpc: '2.0', id: msg.id, result: { protocolVersion: 1, agentCapabilities: {} } });
  } else if (msg.method === 'session/new') {
    const sid = \`sess_parity_\${nextNum++}\`;
    const cwd = msg.params?.cwd ?? process.cwd();
    if (sessionsDir) {
      const dir = path.join(sessionsDir, 'ws-parity', sid);
      fs.mkdirSync(dir, { recursive: true });
      const now = new Date().toISOString();
      fs.writeFileSync(
        path.join(dir, 'session.json'),
        JSON.stringify({
          id: sid,
          title: 'Parity Seed Chat',
          agentMode: 'kiro-desk',
          modelId: 'claude-sonnet-4',
          workspacePaths: [cwd],
          createdAt: now,
          lastModifiedAt: now,
        }),
      );
      const userTurn = JSON.stringify({
        id: \`m_user_\${sid}\`,
        timestamp: now,
        payload: { type: 'user', content: 'Investigate quantum_parity_needle in workspace' },
      });
      const assistantTurn = JSON.stringify({
        id: \`m_asst_\${sid}\`,
        timestamp: now,
        payload: { type: 'assistant', content: 'Found quantum_parity_needle and verified parity.' },
      });
      fs.writeFileSync(path.join(dir, 'messages.jsonl'), \`\${userTurn}\\n\${assistantTurn}\\n\`);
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
  } else if (msg.method === 'session/load') {
    send({
      jsonrpc: '2.0',
      id: msg.id,
      result: {
        sessionId: msg.params?.sessionId ?? 'sess_loaded',
        modes: { currentModeId: 'kiro-desk', availableModes: [] },
        configOptions: [],
      },
    });
  } else if (msg.id !== undefined) {
    send({ jsonrpc: '2.0', id: msg.id, result: {} });
  }
});
`;

async function pollUntil<T>(
  fn: () => Promise<T | null | undefined> | T | null | undefined,
  timeoutMs: number,
  label: string,
): Promise<T> {
  const deadline = Date.now() + timeoutMs;
  let lastError: unknown;
  while (Date.now() < deadline) {
    try {
      const result = await fn();
      if (result !== null && result !== undefined) return result;
    } catch (err) {
      lastError = err;
    }
    await new Promise((r) => setTimeout(r, 25));
  }
  const detail = lastError instanceof Error ? `: ${lastError.message}` : '';
  throw new Error(`Timed out after ${timeoutMs}ms waiting for ${label}${detail}`);
}

async function stopChild(child: ChildProcess | undefined): Promise<void> {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  const exited = new Promise<void>((resolve) => {
    child.once('exit', () => resolve());
  });
  child.kill('SIGTERM');
  const timer = setTimeout(() => {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill('SIGKILL');
    }
  }, 5000);
  timer.unref();
  await exited;
  clearTimeout(timer);
}

function initGitRepo(repoDir: string): void {
  const git = (args: string[]) =>
    execFileSync('git', args, {
      cwd: repoDir,
      stdio: 'pipe',
      env: {
        ...process.env,
        GIT_AUTHOR_NAME: 'Parity Tester',
        GIT_AUTHOR_EMAIL: 'parity@example.com',
        GIT_COMMITTER_NAME: 'Parity Tester',
        GIT_COMMITTER_EMAIL: 'parity@example.com',
      },
    });
  git(['init', '-b', 'main']);
  git(['config', 'user.name', 'Parity Tester']);
  git(['config', 'user.email', 'parity@example.com']);
  fs.writeFileSync(path.join(repoDir, 'hello.txt'), 'line 1\nline 2\n');
  git(['add', 'hello.txt']);
  git(['commit', '-m', 'initial commit']);
}

describe('Rust kiro-desk binary contract parity', { skip: !hasCargo }, () => {
  const TOKEN = 'parity-secret-token-12345';

  let tmpRoot = '';
  let homeDir = '';
  let xdgDir = '';
  let dataDir = '';
  let sessionsDir = '';
  let fileRoot = '';
  let repoDir = '';
  let projectDir = '';
  let webDistDir = '';
  let mockKiroPath = '';

  let serverProc: ChildProcess | undefined;
  let baseUrl = '';
  let wsBaseUrl = '';
  let sessionCookie = '';
  let serverStderr = '';

  function isolatedEnv(): NodeJS.ProcessEnv {
    return {
      ...process.env,
      HOME: homeDir,
      XDG_CONFIG_HOME: xdgDir,
      KIRO_DESK_DATA_DIR: dataDir,
      KIRO_DESK_KIRO_SESSIONS_DIR: sessionsDir,
      KIRO_DESK_FILE_ROOT: fileRoot,
      KIRO_DESK_TOKEN: TOKEN,
      KIRO_DESK_HOST: '127.0.0.1',
      KIRO_DESK_PORT: '0',
      KIRO_DESK_WEB_DIST: webDistDir,
      KIRO_DESK_KIRO_BIN: mockKiroPath,
    };
  }

  async function api(
    method: string,
    urlPath: string,
    opts?: { body?: unknown; cookie?: string },
  ): Promise<{ status: number; headers: Headers; json: Record<string, unknown> }> {
    const headers: Record<string, string> = {};
    if (opts?.cookie) headers.cookie = opts.cookie;
    let body: string | undefined;
    if (opts?.body !== undefined) {
      headers['content-type'] = 'application/json';
      body = JSON.stringify(opts.body);
    }
    const res = await fetch(`${baseUrl}${urlPath}`, { method, headers, body });
    const text = await res.text();
    let json: Record<string, unknown> = {};
    if (text) {
      try {
        json = JSON.parse(text) as Record<string, unknown>;
      } catch {
        json = { raw: text };
      }
    }
    return { status: res.status, headers: res.headers, json };
  }

  before(async () => {
    if (!fs.existsSync(BIN_PATH)) {
      const build = spawnSync('cargo', ['build', '-p', 'kiro-desk-cli', '--bin', 'kiro-desk'], {
        cwd: REPO_ROOT,
        stdio: 'inherit',
      });
      assert.equal(build.status, 0, 'cargo build -p kiro-desk-cli --bin kiro-desk failed');
    }

    tmpRoot = fs.realpathSync(fs.mkdtempSync(path.join(os.tmpdir(), 'kiro-desk-rust-parity-')));
    homeDir = path.join(tmpRoot, 'home');
    xdgDir = path.join(tmpRoot, 'xdg');
    dataDir = path.join(tmpRoot, 'data');
    sessionsDir = path.join(tmpRoot, 'sessions');
    fileRoot = path.join(tmpRoot, 'file-root');
    repoDir = path.join(fileRoot, 'repo');
    projectDir = path.join(fileRoot, 'project');
    webDistDir = path.join(tmpRoot, 'web-dist');

    for (const d of [homeDir, xdgDir, dataDir, sessionsDir, fileRoot, repoDir, projectDir, webDistDir]) {
      fs.mkdirSync(d, { recursive: true });
    }
    fs.writeFileSync(path.join(webDistDir, 'index.html'), '<!doctype html><title>Kiro Desk</title>');
    fs.writeFileSync(path.join(tmpRoot, 'outside.txt'), 'secret outside file root');

    initGitRepo(repoDir);

    mockKiroPath = path.join(tmpRoot, 'mock-kiro-cli');
    fs.writeFileSync(mockKiroPath, MOCK_KIRO_CLI_SCRIPT, { mode: 0o755 });
    fs.chmodSync(mockKiroPath, 0o755);

    let stdoutBuf = '';
    serverProc = spawn(BIN_PATH, ['start'], {
      cwd: repoDir,
      env: isolatedEnv(),
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    serverProc.stdout?.on('data', (chunk: Buffer) => {
      stdoutBuf += chunk.toString('utf8');
    });
    serverProc.stderr?.on('data', (chunk: Buffer) => {
      serverStderr += chunk.toString('utf8');
    });

    const boundUrl = await pollUntil(
      () => {
        if (serverProc?.exitCode !== null) {
          throw new Error(
            `kiro-desk exited early with code ${serverProc?.exitCode}. stdout=${stdoutBuf} stderr=${serverStderr}`,
          );
        }
        const m = /http:\/\/127\.0\.0\.1:(\d+)/.exec(stdoutBuf);
        return m ? `http://127.0.0.1:${m[1]}` : null;
      },
      15_000,
      'bound server URL on stdout',
    );

    baseUrl = boundUrl;
    wsBaseUrl = boundUrl.replace(/^http:/, 'ws:');

    await pollUntil(
      async () => {
        const res = await fetch(`${baseUrl}/api/health`);
        return res.status === 200 ? true : null;
      },
      10_000,
      'GET /api/health readiness',
    );
  });

  after(async () => {
    await stopChild(serverProc);
    if (tmpRoot) {
      fs.rmSync(tmpRoot, { recursive: true, force: true });
    }
  });

  it('GET /api/health returns ok status and metadata', async () => {
    const res = await api('GET', '/api/health');
    assert.equal(res.status, 200);
    assert.equal(res.json.status, 'ok');
    assert.equal(typeof res.json.liveSessions, 'number');
    assert.equal(typeof res.json.uptimeMs, 'number');
    assert.equal(typeof res.json.kiroVersion, 'string');
  });

  it('POST /api/login issues HttpOnly kiro-desk.sid cookie and rejects unauthenticated requests', async () => {
    // Protected routes reject unauthenticated requests with 401.
    const unauthChats = await api('GET', '/api/chats');
    assert.equal(unauthChats.status, 401);
    const unauthProjects = await api('GET', '/api/projects');
    assert.equal(unauthProjects.status, 401);

    // Invalid token -> 401.
    const badLogin = await api('POST', '/api/login', { body: { token: 'wrong-token' } });
    assert.equal(badLogin.status, 401);

    // Valid token -> 200 and Set-Cookie with kiro-desk.sid + HttpOnly.
    const okLogin = await api('POST', '/api/login', { body: { token: TOKEN } });
    assert.equal(okLogin.status, 200);
    assert.equal(okLogin.json.ok, true);

    const setCookie = okLogin.headers.get('set-cookie') ?? '';
    assert.match(setCookie, /kiro-desk\.sid=[^;]+/);
    assert.match(setCookie, /HttpOnly/i);
    sessionCookie = setCookie.split(';')[0]!;

    // Cookie unlocks protected routes.
    const authedChats = await api('GET', '/api/chats', { cookie: sessionCookie });
    assert.equal(authedChats.status, 200);
    assert.ok(Array.isArray(authedChats.json.chats));
  });

  it('supports projects CRUD and steering docs with path traversal rejection', async () => {
    // Create project
    const created = await api('POST', '/api/projects', {
      cookie: sessionCookie,
      body: { cwd: projectDir, name: 'Parity Project' },
    });
    assert.equal(created.status, 200);
    const projectId = created.json.projectId as string;
    assert.ok(projectId);
    assert.equal(created.json.name, 'Parity Project');

    // List projects
    const listed = await api('GET', '/api/projects', { cookie: sessionCookie });
    assert.equal(listed.status, 200);
    const projects = listed.json.projects as Array<{ projectId: string; name: string }>;
    assert.ok(projects.some((p) => p.projectId === projectId && p.name === 'Parity Project'));

    // Rename project via PATCH
    const renamed = await api('PATCH', `/api/projects/${projectId}`, {
      cookie: sessionCookie,
      body: { name: 'Renamed Parity Project' },
    });
    assert.equal(renamed.status, 200);

    // Write AGENTS.md and .kiro/steering/rules.md
    const saveAgents = await api('PUT', `/api/projects/${projectId}/docs`, {
      cookie: sessionCookie,
      body: { path: 'AGENTS.md', content: '# Project Agents\nFollow rules.\n' },
    });
    assert.equal(saveAgents.status, 200);
    assert.equal(saveAgents.json.exists, true);
    assert.equal(saveAgents.json.content, '# Project Agents\nFollow rules.\n');

    const saveSteering = await api('PUT', `/api/projects/${projectId}/docs`, {
      cookie: sessionCookie,
      body: { path: '.kiro/steering/rules.md', content: '# Steering Rules\nBe concise.\n' },
    });
    assert.equal(saveSteering.status, 200);
    assert.equal(saveSteering.json.exists, true);

    // Read docs back
    const docsRes = await api('GET', `/api/projects/${projectId}/docs`, { cookie: sessionCookie });
    assert.equal(docsRes.status, 200);
    const docs = docsRes.json.docs as Array<{ name: string; exists: boolean; content?: string }>;
    const agentsDoc = docs.find((d) => d.name === 'AGENTS.md');
    const rulesDoc = docs.find((d) => d.name === '.kiro/steering/rules.md');
    assert.equal(agentsDoc?.exists, true);
    assert.equal(agentsDoc?.content, '# Project Agents\nFollow rules.\n');
    assert.equal(rulesDoc?.exists, true);
    assert.equal(rulesDoc?.content, '# Steering Rules\nBe concise.\n');

    // Reject traversal and invalid doc names
    for (const badPath of ['../escape.md', '.kiro/steering/../escape.md', 'README.md', '.kiro/steering/nested/a.md']) {
      const bad = await api('PUT', `/api/projects/${projectId}/docs`, {
        cookie: sessionCookie,
        body: { path: badPath, content: 'blocked' },
      });
      assert.equal(bad.status, 400, `expected 400 for doc path ${badPath}, got ${bad.status}`);
    }

    // Delete project
    const deleted = await api('DELETE', `/api/projects/${projectId}`, { cookie: sessionCookie });
    assert.equal(deleted.status, 200);
    const afterDelete = await api('GET', '/api/projects', { cookie: sessionCookie });
    const remaining = afterDelete.json.projects as Array<{ projectId: string }>;
    assert.ok(!remaining.some((p) => p.projectId === projectId));
  });

  it('supports chats CRUD, git operations with traversal rejection, search, analytics, and WebSocket gateway', async () => {
    // Create chat in our initialized git repo
    const created = await api('POST', '/api/chats', {
      cookie: sessionCookie,
      body: { cwd: repoDir },
    });
    assert.equal(created.status, 200);
    const summary = created.json.summary as { chatId: string; title: string };
    const chatId = summary.chatId;
    assert.ok(chatId);

    // List and get chat
    const listed = await api('GET', '/api/chats', { cookie: sessionCookie });
    assert.equal(listed.status, 200);
    const chats = listed.json.chats as Array<{ chatId: string }>;
    assert.ok(chats.some((c) => c.chatId === chatId));

    const detail = await api('GET', `/api/chats/${chatId}`, { cookie: sessionCookie });
    assert.equal(detail.status, 200);

    // Rename & pin chat
    const renamed = await api('POST', `/api/chats/${chatId}/rename`, {
      cookie: sessionCookie,
      body: { title: 'Parity Git Chat' },
    });
    assert.equal(renamed.status, 200);
    const pinned = await api('POST', `/api/chats/${chatId}/pin`, {
      cookie: sessionCookie,
      body: { pinned: true },
    });
    assert.equal(pinned.status, 200);

    // Git routes: modify tracked file, inspect status/diff, stage, unstage, re-stage, commit
    fs.writeFileSync(path.join(repoDir, 'hello.txt'), 'line 1\nline 2 modified\n');

    const status1 = await api('GET', `/api/chats/${chatId}/git/status`, { cookie: sessionCookie });
    assert.equal(status1.status, 200);
    assert.equal(status1.json.isRepo, true);
    const files1 = status1.json.files as Array<{ path: string; staged: boolean }>;
    assert.ok(files1.some((f) => f.path === 'hello.txt' && !f.staged));

    const diff1 = await api('GET', `/api/chats/${chatId}/git/diff?path=hello.txt`, {
      cookie: sessionCookie,
    });
    assert.equal(diff1.status, 200);
    assert.match(String(diff1.json.diff), /line 2 modified/);

    // Path traversal rejection on git routes
    const badDiff = await api('GET', `/api/chats/${chatId}/git/diff?path=../outside.txt`, {
      cookie: sessionCookie,
    });
    assert.ok(badDiff.status === 400 || badDiff.status === 403, `got ${badDiff.status}`);

    const badStage = await api('POST', `/api/chats/${chatId}/git/stage`, {
      cookie: sessionCookie,
      body: { paths: ['../outside.txt'] },
    });
    assert.ok(badStage.status === 400 || badStage.status === 403, `got ${badStage.status}`);

    // Stage -> verify staged -> unstage -> verify unstaged -> stage -> commit -> clean status
    const stageRes = await api('POST', `/api/chats/${chatId}/git/stage`, {
      cookie: sessionCookie,
      body: { paths: ['hello.txt'] },
    });
    assert.equal(stageRes.status, 200);

    const statusStaged = await api('GET', `/api/chats/${chatId}/git/status`, {
      cookie: sessionCookie,
    });
    const stagedFiles = statusStaged.json.files as Array<{ path: string; staged: boolean }>;
    assert.ok(stagedFiles.some((f) => f.path === 'hello.txt' && f.staged));

    const unstageRes = await api('POST', `/api/chats/${chatId}/git/unstage`, {
      cookie: sessionCookie,
      body: { paths: ['hello.txt'] },
    });
    assert.equal(unstageRes.status, 200);

    const statusUnstaged = await api('GET', `/api/chats/${chatId}/git/status`, {
      cookie: sessionCookie,
    });
    const unstagedFiles = statusUnstaged.json.files as Array<{ path: string; staged: boolean }>;
    assert.ok(unstagedFiles.some((f) => f.path === 'hello.txt' && !f.staged));

    await api('POST', `/api/chats/${chatId}/git/stage`, {
      cookie: sessionCookie,
      body: { paths: ['hello.txt'] },
    });
    const commitRes = await api('POST', `/api/chats/${chatId}/git/commit`, {
      cookie: sessionCookie,
      body: { message: 'parity test commit' },
    });
    assert.equal(commitRes.status, 200);

    const statusClean = await api('GET', `/api/chats/${chatId}/git/status`, {
      cookie: sessionCookie,
    });
    assert.deepEqual(statusClean.json.files, []);

    // Search transcripts
    const searchRes = await api('GET', '/api/chats/search?q=quantum_parity_needle', {
      cookie: sessionCookie,
    });
    assert.equal(searchRes.status, 200);
    const hits = searchRes.json.hits as Array<{ chatId: string; snippet: string }>;
    assert.ok(hits.some((h) => h.chatId === chatId), `expected search hit for ${chatId}, got ${JSON.stringify(hits)}`);

    // Usage analytics
    const analyticsRes = await api('GET', '/api/analytics/usage?days=30', {
      cookie: sessionCookie,
    });
    assert.equal(analyticsRes.status, 200);
    assert.equal(analyticsRes.json.days, 30);
    assert.ok(typeof analyticsRes.json.totals === 'object' && analyticsRes.json.totals !== null);
    assert.ok(Array.isArray(analyticsRes.json.daily));
    assert.ok(Array.isArray(analyticsRes.json.byModel));
    assert.ok(Array.isArray(analyticsRes.json.byProject));

    // WebSocket unauthorized -> closes with code 1008
    for (const wsPath of [`/ws/chats/${chatId}`, `/ws?chatId=${chatId}`]) {
      const closeCode = await new Promise<number>((resolve, reject) => {
        const ws = new WebSocket(`${wsBaseUrl}${wsPath}`);
        const timer = setTimeout(() => reject(new Error(`WS unauth timeout on ${wsPath}`)), 5000);
        ws.on('close', (code) => {
          clearTimeout(timer);
          resolve(code);
        });
        ws.on('error', (err) => {
          clearTimeout(timer);
          reject(err);
        });
      });
      assert.equal(closeCode, 1008, `expected 1008 close on unauthenticated ${wsPath}`);
    }

    // WebSocket authenticated -> receives replay_complete and answers ping with pong
    for (const wsPath of [`/ws/chats/${chatId}`, `/ws?chatId=${chatId}`]) {
      await new Promise<void>((resolve, reject) => {
        const ws = new WebSocket(`${wsBaseUrl}${wsPath}`, {
          headers: { Cookie: sessionCookie },
        });
        const timer = setTimeout(() => {
          ws.terminate();
          reject(new Error(`WS auth timeout on ${wsPath}`));
        }, 5000);

        let sawReplayComplete = false;
        ws.on('message', (data) => {
          const msg = JSON.parse(data.toString('utf8')) as { type: string; head?: number };
          if (msg.type === 'replay_complete') {
            sawReplayComplete = true;
            assert.equal(typeof msg.head, 'number');
            ws.send(JSON.stringify({ type: 'ping' }));
          } else if (msg.type === 'pong') {
            assert.equal(sawReplayComplete, true);
            clearTimeout(timer);
            ws.close();
            resolve();
          }
        });
        ws.on('error', (err) => {
          clearTimeout(timer);
          reject(err);
        });
      });
    }

    // Delete chat
    const delRes = await api('DELETE', `/api/chats/${chatId}`, { cookie: sessionCookie });
    assert.equal(delRes.status, 200);
    const afterDel = await api('GET', '/api/chats', { cookie: sessionCookie });
    assert.ok(!(afterDel.json.chats as Array<{ chatId: string }>).some((c) => c.chatId === chatId));
  });

  it('POST /api/login rate-limits repeated invalid attempts from same IP with 429', async () => {
    let saw429 = false;
    let retryAfter: string | null = null;
    for (let i = 0; i < 15; i++) {
      const res = await api('POST', '/api/login', { body: { token: `bad-attempt-${i}` } });
      if (res.status === 429) {
        saw429 = true;
        retryAfter = res.headers.get('retry-after');
        break;
      }
      assert.equal(res.status, 401);
    }
    assert.equal(saw429, true, 'expected 429 after repeated invalid login attempts');
    assert.ok(retryAfter && Number(retryAfter) > 0, `expected positive Retry-After, got ${retryAfter}`);
  });

  it('kiro-desk mcp stdio returns exact tools with zero non-JSON-RPC output on stdout', async () => {
    const child = spawn(BIN_PATH, ['mcp'], {
      cwd: repoDir,
      env: isolatedEnv(),
      stdio: ['pipe', 'pipe', 'pipe'],
    });

    let stdout = '';
    let stderr = '';
    child.stdout.on('data', (chunk: Buffer) => {
      stdout += chunk.toString('utf8');
    });
    child.stderr.on('data', (chunk: Buffer) => {
      stderr += chunk.toString('utf8');
    });

    const requests = [
      JSON.stringify({
        jsonrpc: '2.0',
        id: 1,
        method: 'initialize',
        params: { protocolVersion: '2025-11-25', capabilities: { elicitation: { form: {} } } },
      }),
      JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }),
      JSON.stringify({ jsonrpc: '2.0', id: 2, method: 'tools/list' }),
    ];
    child.stdin.write(`${requests.join('\n')}\n`);
    child.stdin.end();

    const exitCode = await new Promise<number | null>((resolve, reject) => {
      const timer = setTimeout(() => {
        child.kill('SIGKILL');
        reject(new Error(`kiro-desk mcp timed out. stdout=${stdout} stderr=${stderr}`));
      }, 10_000);
      child.once('exit', (code) => {
        clearTimeout(timer);
        resolve(code);
      });
    });

    assert.equal(exitCode, 0, `mcp exited with ${exitCode}; stderr=${stderr}`);
    const lines = stdout.split('\n').filter((l) => l.length > 0);
    assert.equal(lines.length, 2, `expected exactly 2 JSON-RPC lines on stdout, got: ${JSON.stringify(lines)}`);

    const parsed = lines.map((line) => {
      let obj: Record<string, unknown>;
      try {
        obj = JSON.parse(line) as Record<string, unknown>;
      } catch (err) {
        assert.fail(`non-JSON-RPC line emitted to stdout: ${JSON.stringify(line)} (${err})`);
      }
      assert.equal(obj.jsonrpc, '2.0');
      return obj;
    });

    assert.equal(parsed[0]!.id, 1);
    const initResult = parsed[0]!.result as { serverInfo?: { name?: string }; protocolVersion?: string };
    assert.equal(initResult.protocolVersion, '2025-11-25');
    assert.equal(initResult.serverInfo?.name, 'kiro-desk-generative-ui');

    assert.equal(parsed[1]!.id, 2);
    const toolsResult = parsed[1]!.result as { tools: Array<{ name: string }> };
    assert.deepEqual(
      toolsResult.tools.map((t) => t.name),
      ['read_me', 'show_widget', 'show_choice'],
    );
  });
});
