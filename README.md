<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/banner.svg" alt="Kiro Desk banner" width="100%"/>
</p>

<p align="center">
<a href="https://github.com/luandnh/kiro-desk/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-yellow.svg" alt="License: MIT"/></a>
<a href="https://github.com/luandnh/kiro-desk/actions/workflows/test.yml"><img src="https://github.com/luandnh/kiro-desk/actions/workflows/test.yml/badge.svg" alt="Tests"/></a>
</p>

<p align="center">
<a href="https://github.com/luandnh/kiro-desk/blob/main/README.vi.md">Đọc bằng tiếng Việt</a>
</p>

A web workspace for [`kiro-cli`](https://kiro.dev) over its Agent Client Protocol (ACP). Start a long Kiro task and it keeps running server-side; on reconnect, the client replays exactly what it missed.

<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/demo.gif" alt="Kiro Desk demo" width="100%"/>
</p>

## Why Kiro Desk

- **Never lose a long task.** Close the tab, lose Wi-Fi, switch devices. The task keeps running on the server and the client replays what it missed.
- **Use Kiro from anywhere.** Phone, tablet, or another laptop, installed as a PWA.
- **See what the agent is doing.** Tool calls, subagents, diagrams, and files render live.

## Feature tour

### Long tasks survive disconnects
Start a prompt, close the tab mid-turn, reopen: the transcript catches up exactly where it left off.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/reconnect.gif" alt="Disconnect and replay" width="85%"/></p>

### Chats, projects, and external sessions
Search, rename, pin, and group by date. Branch from any turn, edit a message, or export as Markdown. Group chats by project folder, and continue sessions started in the terminal or Kiro IDE.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/chats.gif" alt="Chat management and branching" width="85%"/></p>

### Workspace panel, Git review, and Ask Kiro
Browse workspace files, inspect and stage/unstage/discard/commit Git diffs, and view session artifacts (`show_widget`, Mermaid diagrams, touched files) in one tabbed aside. Highlight code in file preview to insert `@path#Lstart-Lend` and the snippet straight into the composer, and switch between branched chats or spot mid-chat model changes at a glance.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workspace.gif" alt="Workspace panel, Git diff, artifacts, and Ask Kiro selection" width="85%"/></p>

### Project home, centralized approvals, prompt queue, and shortcuts
Open a project's overview page to see its chats, 30-day usage stats, and edit `AGENTS.md` or `.kiro/steering/*.md` inline. Approve tool permissions and answer `show_choice` prompts directly on Activity, queue follow-up prompts while a turn runs (`Cmd/Ctrl+Enter`), start temporary chats kept out of sidebar history, recall prompt history with `↑`/`↓`, and navigate via global shortcuts (`Cmd/Ctrl+K`, `?`).

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workflow.gif" alt="Project home, centralized approvals, prompt queue, and keyboard shortcuts" width="85%"/></p>

### Rich rendering
Markdown, LaTeX, Mermaid diagrams, syntax-highlighted code, tool-call summaries, subagent transcripts, inline interactive widgets (`show_widget`), and option prompts (`show_choice`).

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/rendering.gif" alt="Rich rendering and widgets" width="85%"/></p>

### Model, effort, and agent per chat
Pick them per chat and watch live context usage and credits.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/model-picker.gif" alt="Model, effort and agent picker" width="85%"/></p>

### Settings, themes, and PWA
Manage kiro defaults, MCP servers, skills, and signed-in devices. Light, dark, or system theme, standard or wide column. Installable on desktop and home screen.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/settings.gif" alt="Settings and themes" width="85%"/></p>

## Quick start

```bash
git clone https://github.com/luandnh/kiro-desk.git
cd kiro-desk && npm install && npm run build
npm start    # prints an access token and the URL to open
```

Needs Node 24+ and [`kiro-cli`](https://kiro.dev) 3.x, installed and logged in. Details below.

## Install & Run

Requires Node 24+ and [`kiro-cli`](https://kiro.dev) 3.x (installed and logged in).

```bash
git clone https://github.com/luandnh/kiro-desk.git
cd kiro-desk
npm install
npm run build
npm start                  # prints an access token and the URL to open
```

You can also link the CLI globally from the checkout:

```bash
npm link --workspace @luandnh/kiro-desk
kiro-desk                  # starts the server in the foreground
kiro-desk service install  # optional: install as a systemd user service
```

| Command | Description |
|---|---|
| `kiro-desk start` | Run the server in the foreground (default) |
| `kiro-desk token` | Print the access token |
| `kiro-desk reset-token [value]` | Set a new token and sign every device out |
| `kiro-desk doctor` | Check kiro-cli, settings, data directory, web app, and MCP server |
| `kiro-desk mcp` | Run the widget MCP server on stdio (kiro spawns this for you) |
| `kiro-desk service install \| uninstall \| status` | Manage the systemd user service |

The `kiro-desk` agent gets the widget tools automatically. To enable them for another agent:

```bash
kiro-cli mcp add --name kiro-desk --agent <agent> --command kiro-desk --args mcp
```

## Desktop App

Download a standalone installer for macOS (`.dmg` / `.zip`), Linux (`.AppImage` / `.deb`), or Windows (`.msi` / `.exe`) — as well as the standalone native Rust `kiro-desk` CLI binary — from [GitHub Releases](https://github.com/luandnh/kiro-desk/releases). Both the Electron app (bundled Node 24 runtime) and the native Tauri v2 app (embedded Rust backend) auto-sign in locally, keep tasks running in the system tray when the window is closed, and provide native notifications and folder picking.

On macOS, unsigned builds may be quarantined by Gatekeeper. Clear the quarantine flag once after copying to `/Applications`:

```bash
xattr -cr "/Applications/Kiro Desk.app"
```

To run or package the Electron desktop app from source:

```bash
npm run dev:desktop       # build and launch the Electron desktop app locally
npm run package:desktop   # build Electron installers into desktop/release/
```

To run or build the native Tauri v2 desktop app from source (requires Rust >= 1.85 via `rustup`, the Tauri v2 CLI, and Linux WebKitGTK libs below):

```bash
cargo install tauri-cli --version "^2"
npm run dev:tauri         # build web UI and launch the Tauri v2 desktop app
npm run build:tauri       # build native installers into target/release/bundle/
```

On Linux, install the WebKitGTK / Tauri v2 system libraries first:

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config
```

## Configuration

Settings live in `~/.config/kiro-desk/config.json` (written `0600`). Launch-specific settings can also be set via environment variables, which override the file.

| Config key | Variable | Default | Description |
|---|---|---|---|
| `host` | `KIRO_DESK_HOST` | `0.0.0.0` | Bind address |
| `port` | `KIRO_DESK_PORT` | `4319` | Server port |
| `token` | `KIRO_DESK_TOKEN` | _(generated)_ | Exchanged at login for a per-device cookie |
| `kiroBin` | `KIRO_DESK_KIRO_BIN` | `kiro-cli` | Path to `kiro-cli` |
| `defaultCwd` | | cwd | Working directory for new chats |
| `defaultAgent` | | `kiro-desk` | Agent for new chats when kiro's `chat.defaultAgent` is unset |
| `fileRoot` | | `/` | Root directory the file browser and projects are confined to |
| `kiroSessionsDir` | | `~/.kiro/sessions` | kiro's session directory |
| `maxLiveSessions` | | `6` | Maximum concurrent kiro processes |
| `maxUploadBytes` | | `104857600` | Largest allowed upload size (bytes) |
| _(env only)_ | `KIRO_DESK_DATA_DIR` | `~/.kiro-desk` | Where `kiro-desk.db` and uploads live |
| _(env only)_ | `KIRO_DESK_WEB_DIST` | beside bundle | Built web app directory to serve |

Beyond your LAN, place a TLS reverse proxy in front that forwards WebSocket upgrades with a long read timeout. The PWA requires HTTPS.

## Security

Kiro Desk allows every tool call kiro asks permission for, once, so treat access to Kiro Desk as equivalent to a shell on the machine. kiro's deny rules still apply, and no "always allow" rule is saved. The access token is stored only as a hash, and `/api/login` rate-limits failures per address. See [SECURITY.md](https://github.com/luandnh/kiro-desk/blob/main/SECURITY.md) for reporting vulnerabilities.

## Development

```bash
npm install
KIRO_DESK_TOKEN=dev npm run dev   # run server and web dev servers together
npm run typecheck                 # type-check all workspaces
npm test                          # run unit and DOM tests
npm run build                     # build shared, web, and server bundle
npm run e2e                       # end-to-end replay test
```

### Rust Backend & Tauri v2

Requires [`rustup`](https://rustup.rs/) (Rust >= 1.85, edition 2024), `cargo install tauri-cli --version "^2"`, and on Linux the WebKitGTK packages listed above (`libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config`).

```bash
npm run test:rust                         # alias for `cargo test --workspace`
cargo test --workspace                    # run Rust unit and integration tests
cargo build --release --bin kiro-desk     # build standalone native Rust CLI/server binary
npx tsx --test tests/rust-parity.test.ts  # run HTTP/WS contract parity suite against Rust binary
npm run dev:tauri                         # launch Tauri v2 desktop app in dev mode
npm run build:tauri                       # package Tauri v2 desktop installers
```

Workspaces:
- `shared/` — shared protocol and DTO types
- `web/` — React 19 + Zustand 5 + Vite 8 frontend
- `server/` — Fastify 5 + WebSocket backend and CLI
- `desktop/` — Electron standalone desktop app and packaging config
- `crates/` — native Rust backend (`kiro-desk-core`, `kiro-desk-mcp`, `kiro-desk-server`, `kiro-desk-cli`)
- `src-tauri/` — Tauri v2 native desktop app

Design tokens and UI conventions are documented in [DESIGN.md](https://github.com/luandnh/kiro-desk/blob/main/DESIGN.md) and [PRODUCT.md](https://github.com/luandnh/kiro-desk/blob/main/PRODUCT.md). Architecture and development guidelines live in [AGENTS.md](https://github.com/luandnh/kiro-desk/blob/main/AGENTS.md).

## Attribution

Kiro Desk is a derivative work based on [casper](https://github.com/joeyshi12/casper) by Joey Shi, extended with additional features and a redesigned UI.

## License

MIT. See [LICENSE](https://github.com/luandnh/kiro-desk/blob/main/LICENSE).
