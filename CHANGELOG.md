# Changelog

All notable changes to Kiro Desk will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.2.0] - 2026-12-21

### Added
- **Native Rust Backend (`crates/`)**: Full Axum + Tokio + bundled SQLite/FTS5 backend (`kiro-desk-core`, `kiro-desk-mcp`, `kiro-desk-server`, `kiro-desk-cli`) with HTTP, WebSocket, ACP v3, MCP stdio (`show_widget`, `show_choice` elicitation), and SQLite contract parity plus a standalone `kiro-desk` Rust CLI binary.
- **Tauri v2 Desktop App (`src-tauri/`)**: Lightweight native desktop shell embedding `kiro-desk-server` in-process with loopback-only single-use WebView cookie bootstrap, self-contained MCP stdio dispatch, macOS overlay titlebar + template tray icon, native OS notifications, Launch at Login, Allow LAN access toggle with OS-clipboard-only token copy, and transparent `window.kiroDesktop` renderer bridge parity.
- **Electron Desktop App (`desktop/`)**: Desktop wrapper with macOS overlay titlebar, monochrome tray icon, native notifications, OS folder picker, Launch at Login, and Desktop Settings card for LAN access.
- **CI & Cross-Platform Release Matrix**: Added Rust format/clippy/test/parity CI job (`.github/workflows/test.yml`) and cross-platform Tauri installer + Rust CLI binary release jobs for macOS, Linux, and Windows (`.github/workflows/release.yml`).

## [1.1.0] - 2026-12-20

### Added
- **Tabbed Workspace Panel (`Files` | `Changes` | `Artifacts`)**: Inspect Git status and inline unified diffs, stage/unstage/discard files, commit from the browser, and browse session artifacts (`show_widget`, Mermaid diagrams, written/edited files).
- **Interactive "Ask Kiro" selection**: Highlight code or text in `FilePreview` to insert `@path#Lstart-Lend` and a fenced snippet into the Composer.
- **Centralized Approvals**: Approve/deny pending tool permissions and answer `show_choice` prompts inline on `/activity` without switching chats.
- **Prompt Queue**: Queue follow-up prompts while a turn runs (`Queue` / `Cmd/Ctrl+Enter`), edit or remove queued items, and auto-dispatch them sequentially as each turn finishes.
- **Branch Lineage Switcher**: Persist `parentChatId` and `branchedFromMessageId` on branched chats with a header popover to jump between parent and child branches.
- **Project Home & Steering Editor (`/p/:projectId/overview`)**: View project chats, 30-day usage stats, and edit `AGENTS.md` and `.kiro/steering/*.md` inline (confined to `fileRoot`).
- **Global Shortcuts & Prompt History**: Added `Cmd/Ctrl+K` (Search), `Cmd/Ctrl+Shift+O` (New chat), `Cmd/Ctrl+B` (Sidebar), `Cmd/Ctrl+Shift+F` (Workspace panel), `?` (`ShortcutsModal`), and `↑`/`↓` prompt history recall in an empty Composer.
- **Per-Message Model Badge & Temporary Chat**: Show a zero-shift model badge inside the assistant action row on multi-model chats, and add a Temporary chat (`ephemeral`) toggle kept out of persistent sidebar history.
- Feature demo GIFs (`workspace.gif` and `workflow.gif`) in `README.md` and `README.vi.md`.

### Changed
- Upgraded dependencies: React & ReactDOM 19, TypeScript 7 (`tsconfig.base.json` migrated off deprecated `baseUrl`), Vite 8 & `@vitejs/plugin-react` 6, Pino 10, `@fastify/websocket` 11.3.8, and GitHub Actions (`checkout@v7`, `setup-node@v7`).

## [1.0.1] - 2026-12-19

### Fixed
- README images and links use absolute URLs so they render on the npm package page.

## [1.0.0] - 2026-12-19

### Added
- Rebranded as **Kiro Desk** with custom ghost-on-desk vector logo, PWA icons, favicon, and README banner.
- Bilingual documentation (`README.md` and `README.vi.md`).
- Projects: group chats by folder inside `fileRoot` with a Scratch workspace fallback.
- External sessions: browse, filter, read, and adopt sessions created in the terminal or Kiro IDE.
- Conversation actions and Markdown export (copy, branch, export message/conversation).
- Revamped UI with light/dark/system themes, selectable chat width, theme-aware code highlighting, Mermaid diagrams, and widget theming.
- Community and repository health files (`SECURITY.md`, `CONTRIBUTING.md`, `CODE_OF_CONDUCT.md`, `.editorconfig`, issue/PR templates, Dependabot).

### Changed
- Package, CLI binary, environment variable prefix (`KIRO_DESK_*`), config/data directories (`~/.config/kiro-desk`, `~/.kiro-desk`), database (`kiro-desk.db`), systemd service (`kiro-desk.service`), and kiro agent (`kiro-desk`) aligned under the Kiro Desk brand.
- Kept CI workflow focused on multi-version Node testing (`.github/workflows/test.yml`).

### Attribution
- Derived from [casper](https://github.com/joeyshi12/casper) by Joey Shi under the MIT License.
