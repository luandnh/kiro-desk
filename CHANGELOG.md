# Changelog

All notable changes to Kiro Desk will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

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
