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

A native desktop workspace for [`kiro-cli`](https://kiro.dev) over its Agent Client Protocol (ACP), with a web/PWA companion. Start a long Kiro task and it keeps running server-side; on reconnect, the client replays exactly what it missed. Kiro Desk is an Operator's Console: the transcript is a work log, the workspace is the frame, and mono is the voice of the machine.

<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/demo.gif" alt="Kiro Desk demo" width="100%"/>
</p>

## Why Kiro Desk

- **Desktop app first.** The native Tauri v2 app for macOS, Linux, and Windows is the primary build: the Rust backend runs in-process (no Node.js runtime), a tray keeps tasks alive when the window closes, and notifications, file preview windows, folder picking, and updates are native.
- **Never lose a long task.** Close the window or tab, lose Wi-Fi, switch devices. The task keeps running on the server and the client replays what it missed.
- **Use Kiro from anywhere.** The same server and web/PWA client are the companion for a phone, tablet, or another laptop over your network.
- **A workspace, not just a chat.** A 52px status rail states the working directory, Git branch, agent, model, and context usage; split view keeps two chats side by side; file previews dock beside the chat or open in their own window.
- **See what the agent is doing.** Tool-call groups, subagent transcripts, the live Agent Office, and an integrated terminal show the work as it happens.

## Feature tour

### Long tasks survive disconnects
Start a prompt, close the window or tab mid-turn, reopen: the transcript catches up exactly where it left off. In the desktop app the tray keeps Kiro Desk running while the window is closed.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/reconnect.gif" alt="Disconnect and replay" width="85%"/></p>

### Chats, projects, and the icon rail
Search, rename, pin, archive, and group by date; give each chat its own icon. Branch from any turn, edit a message, or export as Markdown. Group chats by project folder, and continue sessions started in the terminal or Kiro IDE in External sessions. The 48px sidebar icon rail opens Chats, Search, Activity, Analytics, Office, and External sessions, with Settings and the theme toggle at the bottom; it stays visible when the chat list is collapsed, and on phones the sidebar remains a drawer. Live status glyphs mark chats that are running, waiting for a choice or permission, or stopped/failed. Select prose in the transcript to copy it or quote it straight into the composer, and turn headers read like a work log (`you · HH:MM`, `kiro · <model> · HH:MM`) while user messages stay right-aligned bubbles.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/chats.gif" alt="Chats, projects, the icon rail, and status glyphs" width="85%"/></p>

### Workspace status rail, tabs, preview dock, and @ mentions
The 52px chat header is a workspace status rail: cwd, Git branch, agent, model, and a context ring. Segments deep-link to their tabs (Files, Changes, Config), each segment can be shown or hidden per browser, and on phones the rail collapses to the cwd and the context ring. The aside holds Files, Changes, Artifacts, Workflow, and Config tabs: Git review stages, unstages, discards, and commits diffs, and Artifacts gathers widgets, Mermaid diagrams, and touched files. File preview docks beside the chat with a remembered resizable width, or pops out into its own window: a native child window in the desktop app, a sized browser popup on web. Highlight code in a preview to insert `@path#Lstart-Lend` into the composer (Ask Kiro), drag files or folders in as context pills, and mention workspace folders as well as files with `@` and hints.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workspace.gif" alt="Workspace status rail, tabs, docked preview, and @ mentions" width="85%"/></p>

### Terminal
An integrated terminal runs a PTY inside a chat panel, toggled with `` Ctrl+` ``. Output is coalesced server-side and batched into one write per animation frame, rendered with `@xterm/addon-webgl` and an automatic DOM fallback.

### Split view, approvals, and shortcuts
Split view puts two chats side by side on desktop (1024px and wider): toggle it with `Cmd/Ctrl+\` or choose **Split right** from a sidebar row's ⋮ menu. The second pane is a read-only snapshot, because Kiro Desk drives one live session at a time; its pane menu can replace it with a new chat or remove it from the split. Approve tool permissions and answer `show_choice` prompts directly on Activity, queue follow-up prompts while a turn runs (`Cmd/Ctrl+Enter`), start temporary chats kept out of sidebar history, recall prompt history with `↑`/`↓`, and navigate via the command palette (`Cmd/Ctrl+K`) and shortcuts (`?`). Open a project's home page to see its chats, 30-day usage stats, and edit `AGENTS.md` or `.kiro/steering/*.md` inline.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workflow.gif" alt="Split view, centralized approvals, prompt queue, and shortcuts" width="85%"/></p>

### Rich rendering and the work log
Markdown, LaTeX, Mermaid diagrams, syntax-highlighted code, grouped tool calls, subagent transcripts, inline interactive widgets (`show_widget`), and option prompts (`show_choice`). The transcript is a work log: mono turn headers with a hairline rule, right-aligned user bubbles, log-styled compaction, turn-ending, and interrupted rows, and a running activity ticker above the composer in a fixed slot.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/rendering.gif" alt="Rich rendering, tool calls, and the work-log transcript" width="85%"/></p>

### Agent Office
Watch and interact with live agents in a hand-drawn 16-bit 2.5D pixel-art office: a warm four-zone diorama room (Work Zone with 2.5D workstations, Meeting Corner with whiteboard and huddle table, Pantry & Coffee Bar, and Lounge + Tech Server Corner) with dynamic Y-sorting, ambient drop shadows, and a cast of modular 24×28 chibi sprites paired with crisp pixel SVG avatars in the agent list below. The lead agent wears a headset at the lead desk while subagents take distinct role outfits and move along open corridors between stations; agents react with a brief startle (`!`) wave when you walk in, show rich role/activity tooltips on hover, and respond with confetti and status-aware speech bubbles when clicked. Click room objects to interact with the space—cycle **Day / Dusk / Night** lighting through the panoramic window, knock on the door, brew fresh espresso, or run server rack LED diagnostics. The stage draws at crisp integer pixel scale and remembers its width per browser. Open **Agent office** from a chat header to see one session, or **Office** in the sidebar rail to see every live session in mini rooms. Each view has its own switch in **Settings → General → Agent office**.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/office.gif" alt="Agent Office" width="85%"/></p>

### Model, effort, and agent per chat
Pick model, effort, and agent per chat, and watch live context usage and credits, including the context ring in the status rail.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/model-picker.gif" alt="Model, effort and agent picker" width="85%"/></p>

### Settings, typography, and themes
Search settings across every tab, with scope labels (`all devices`, `this browser`, `this device`). Manage kiro defaults, MCP servers, skills, and signed-in devices (web; hidden in the desktop app, which is single-user). Light, dark, or system theme, standard or wide column, and a Font preference: **System** uses the macOS San Francisco stack by default, with **Rounded**, **Serif**, and **Mono** local stacks; no fonts are downloaded. On desktop, **Settings → Desktop** covers launch at login, confirm before quitting, close to tray, LAN access, native notifications (toggle, permission, and **Send test**) and app updates. The web/PWA client is the companion and installs on desktop and home screen.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/settings.gif" alt="Settings, typography, and themes" width="85%"/></p>

## Quick start

**Desktop app (recommended — the primary build, no Node.js required):** download the native Tauri v2 installer for macOS (`.dmg`), Linux (`.AppImage` / `.deb`), or Windows (`.msi` / `.exe`) from [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest).

The standalone CLI and the web/PWA client below are companions: the CLI can run the same server in the foreground or as a user service, and any browser on your network can connect to it.

**Homebrew (macOS / Linux):**

```bash
brew install --cask luandnh/tap/kiro-desk   # macOS Desktop App
brew install luandnh/tap/kiro-desk          # standalone Rust CLI
```

**One-line installer (macOS / Linux):**

```bash
# Install the standalone native Rust `kiro-desk` CLI
curl -fsSL https://raw.githubusercontent.com/luandnh/kiro-desk/main/scripts/install.sh | sh

# macOS: install both the CLI and Kiro Desk.app into /Applications
curl -fsSL https://raw.githubusercontent.com/luandnh/kiro-desk/main/scripts/install.sh | sh -s -- --app
```

Needs [`kiro-cli`](https://kiro.dev) 3.x installed and logged in.

## Install & Run

Requires [`kiro-cli`](https://kiro.dev) 3.x (installed and logged in).

### Standalone CLI

Install the prebuilt native Rust binary via `install.sh` above, download `kiro-desk-<os>-<arch>` from [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest), or publish/use the Homebrew Tap templates in [`packaging/homebrew/`](https://github.com/luandnh/kiro-desk/tree/main/packaging/homebrew):

```bash
kiro-desk                  # starts the server in the foreground and prints the access token
kiro-desk service install  # optional: install as a systemd (Linux) or launchd (macOS) user service
```

| Command | Description |
|---|---|
| `kiro-desk start` | Run the server in the foreground (default) |
| `kiro-desk token` | Print the access token |
| `kiro-desk reset-token [value]` | Set a new token and sign every device out |
| `kiro-desk doctor` | Check kiro-cli, settings, data directory, web app, and MCP server |
| `kiro-desk mcp` | Run the widget MCP server on stdio (kiro spawns this for you) |
| `kiro-desk service install \| uninstall \| status` | Manage the systemd / launchd user service |

The `kiro-desk` agent gets the widget tools automatically. To enable them for another agent:

```bash
kiro-cli mcp add --name kiro-desk --agent <agent> --command kiro-desk --args mcp
```

## Desktop App

Download a standalone native Tauri v2 installer for macOS (`.dmg`), Linux (`.AppImage` / `.deb`), or Windows (`.msi` / `.exe`) from [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest). The desktop app is the complete shell: it embeds the Rust backend in-process (no Node.js runtime required), auto-signs in locally, keeps tasks running in the system tray when the window is closed, sends native notifications (**Settings → Desktop → Notifications**: enable toggle, permission status, and **Send test**; the browser push card is hidden on desktop), opens a popped-out file preview in a native child window (the web client falls back to a sized browser popup), picks folders natively, can allow LAN access so phones and tablets on the same Wi-Fi connect with the access token, hides the signed-in devices list since it is a single-user local app, and checks for updates from GitHub Releases (**Settings → Desktop → App updates** or **Tray → Check for Updates…**). Desktop settings also include launch at login, confirm before quitting, and close to tray. Maximize is consolidated on the chat title, with the titlebar double-click and the window-maximize button removed. The PWA service worker leaves the desktop bootstrap and preview routes alone, so popping out a preview opens the preview window instead of landing back in the app shell.

On macOS, unsigned builds downloaded manually may be quarantined by Gatekeeper (`install.sh --app` clears this automatically). Clear the quarantine flag once after copying to `/Applications`:

```bash
xattr -cr "/Applications/Kiro Desk.app"
```

### Signed Auto-Updates (`tauri-plugin-updater`)

The app checks `https://github.com/luandnh/kiro-desk/releases/latest/download/latest.json` when a signing public key is configured in `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`) and `TAURI_SIGNING_PRIVATE_KEY` is set in GitHub Actions Secrets; unsigned builds gracefully fall back to checking the GitHub Releases API and opening the latest release download page.

To run or build the native Tauri v2 desktop app from source (requires Rust >= 1.85 via `rustup`, the Tauri v2 CLI, and Linux WebKitGTK libs below):

```bash
cargo install tauri-cli --version "^2"
npm run dev:tauri         # cargo tauri dev: build web UI and launch the Tauri v2 desktop app
npm run build:tauri       # cargo tauri build: build native installers into target/release/bundle/
```

Tauri v2 app commands are declared in the app manifest and capability permissions (`src-tauri/build.rs` and `src-tauri/capabilities/`), which covers remote-origin bridge calls such as maximize and Desktop settings; this is build plumbing, so no action is needed by users.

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
KIRO_DESK_TOKEN=dev npm run dev   # run Rust backend and web dev server together
npm run typecheck                 # type-check TS workspaces
npm test                          # run web DOM and Rust contract parity tests
npm run build                     # build shared types and web bundle (web/dist)
```

### Rust Backend & Tauri v2

Requires [`rustup`](https://rustup.rs/) (Rust >= 1.85, edition 2024), `cargo install tauri-cli --version "^2"`, and on Linux the WebKitGTK packages listed above (`libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config`).

```bash
npm run test:rust                         # alias for `cargo test --workspace`
cargo test --workspace                    # run Rust unit and integration tests
cargo build --release --bin kiro-desk     # build standalone native Rust CLI/server binary
npx tsx --test tests/rust-parity.test.ts  # run HTTP/WS contract parity suite against Rust binary
npm run dev:tauri                         # cargo tauri dev: launch Tauri v2 desktop app in dev mode
npm run build:tauri                       # cargo tauri build: package Tauri v2 desktop installers
```

Workspaces:
- `shared/` — shared protocol and DTO types
- `web/` — React 19 + Zustand 5 + Vite 8 frontend
- `crates/` — native Rust backend (`kiro-desk-core`, `kiro-desk-mcp`, `kiro-desk-server`, `kiro-desk-cli`)
- `src-tauri/` — Tauri v2 native desktop app

Design tokens and UI conventions are documented in [DESIGN.md](https://github.com/luandnh/kiro-desk/blob/main/DESIGN.md) and [PRODUCT.md](https://github.com/luandnh/kiro-desk/blob/main/PRODUCT.md). Architecture and development guidelines live in [AGENTS.md](https://github.com/luandnh/kiro-desk/blob/main/AGENTS.md).

## Attribution

Kiro Desk is a derivative work based on [casper](https://github.com/joeyshi12/casper) by Joey Shi, extended with additional features and a redesigned UI.

## License

MIT. See [LICENSE](https://github.com/luandnh/kiro-desk/blob/main/LICENSE).
