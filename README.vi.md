<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/banner.svg" alt="Kiro Desk banner" width="100%"/>
</p>

<p align="center">
<a href="https://github.com/luandnh/kiro-desk/blob/main/LICENSE"><img src="https://img.shields.io/badge/license-MIT-yellow.svg" alt="License: MIT"/></a>
<a href="https://github.com/luandnh/kiro-desk/actions/workflows/test.yml"><img src="https://github.com/luandnh/kiro-desk/actions/workflows/test.yml/badge.svg" alt="Tests"/></a>
</p>

<p align="center">
<a href="https://github.com/luandnh/kiro-desk/blob/main/README.md">Read in English</a>
</p>

Giao diện web workspace cho [`kiro-cli`](https://kiro.dev) thông qua Agent Client Protocol (ACP). Tác vụ dài chạy liên tục phía server; khi kết nối lại, client tự động replay chính xác phần bị lỡ.

<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/demo.gif" alt="Kiro Desk demo" width="100%"/>
</p>

## Vì sao chọn Kiro Desk

- **Không mất tác vụ dài.** Đóng tab, mất Wi-Fi hay đổi thiết bị đều không sao. Tác vụ vẫn chạy trên server và client replay phần bị lỡ.
- **Dùng Kiro ở mọi nơi.** Điện thoại, máy tính bảng hay laptop khác, cài như một PWA.
- **Thấy agent đang làm gì.** Tool call, subagent, sơ đồ và file hiển thị trực tiếp.

## Tính năng nổi bật

### Tác vụ dài không bị gián đoạn khi mất kết nối
Gửi prompt, đóng tab giữa chừng, mở lại: transcript bắt kịp đúng chỗ đang dở.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/reconnect.gif" alt="Mất kết nối và replay" width="85%"/></p>

### Chats, projects và external sessions
Tìm kiếm, đổi tên, ghim, nhóm theo ngày. Branch từ bất kỳ lượt nào, sửa tin nhắn hoặc xuất sang Markdown. Nhóm chat theo thư mục project và tiếp tục các session tạo từ terminal hoặc Kiro IDE.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/chats.gif" alt="Quản lý chat" width="85%"/></p>

### Bảng Workspace, xem Git diff và Ask Kiro
Duyệt file, xem/stage/unstage/discard/commit Git diff và theo dõi artifacts (`show_widget`, sơ đồ Mermaid, file đã chỉnh) trong một bảng tab bên phải. Bôi đen đoạn code trong xem trước file để chèn `@path#Lstart-Lend` kèm trích đoạn thẳng vào ô nhập prompt, chuyển nhanh giữa các nhánh chat và nhận biết model thay đổi theo từng tin nhắn.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workspace.gif" alt="Bảng Workspace, Git diff, artifacts và Ask Kiro" width="85%"/></p>

### Trang tổng quan Project, duyệt quyền tập trung, hàng đợi prompt và phím tắt
Mở trang tổng quan project để xem danh sách chat, thống kê credit 30 ngày và chỉnh sửa trực tiếp `AGENTS.md` hoặc `.kiro/steering/*.md`. Duyệt quyền tool và trả lời `show_choice` ngay trên trang Activity, xếp hàng prompt nối tiếp khi lượt đang chạy (`Cmd/Ctrl+Enter`), tạo Temporary chat không lưu vào sidebar, xem lại lịch sử prompt bằng `↑`/`↓` và thao tác nhanh bằng phím tắt toàn cục (`Cmd/Ctrl+K`, `?`).

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workflow.gif" alt="Trang Project, duyệt quyền tập trung, hàng đợi prompt và phím tắt" width="85%"/></p>

### Hiển thị phong phú
Markdown, LaTeX, sơ đồ Mermaid, code highlight, tóm tắt tool call, transcript subagent, widget tương tác inline (`show_widget`) và lựa chọn nhanh (`show_choice`).

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/rendering.gif" alt="Hiển thị phong phú" width="85%"/></p>

### Model, effort và agent cho từng chat
Chọn riêng cho mỗi chat, theo dõi context usage và credits trực tiếp.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/model-picker.gif" alt="Chọn model, effort và agent" width="85%"/></p>

### Settings, giao diện và PWA
Quản lý mặc định của kiro, MCP servers, skills và thiết bị đã đăng nhập. Chế độ sáng, tối hoặc theo hệ thống, cột chat tiêu chuẩn hoặc rộng. Cài được lên desktop và màn hình chính.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/settings.gif" alt="Settings và giao diện" width="85%"/></p>

## Bắt đầu nhanh

```bash
git clone https://github.com/luandnh/kiro-desk.git
cd kiro-desk && npm install && npm run build
npm start    # in ra access token và URL truy cập
```

Cần Node 24+ và [`kiro-cli`](https://kiro.dev) 3.x đã cài và đăng nhập. Chi tiết bên dưới.

## Cài đặt & Chạy

Yêu cầu Node 24+ và [`kiro-cli`](https://kiro.dev) 3.x đã đăng nhập.

```bash
git clone https://github.com/luandnh/kiro-desk.git
cd kiro-desk
npm install
npm run build
npm start                  # in ra access token và URL truy cập
```

Có thể link CLI dùng global từ repo:

```bash
npm link --workspace @luandnh/kiro-desk
kiro-desk                  # chạy server ở foreground
kiro-desk service install  # tùy chọn: cài thành systemd user service
```

| Lệnh | Mô tả |
|---|---|
| `kiro-desk start` | Chạy server ở foreground (mặc định) |
| `kiro-desk token` | In access token hiện tại |
| `kiro-desk reset-token [value]` | Đặt token mới và đăng xuất tất cả thiết bị |
| `kiro-desk doctor` | Kiểm tra kiro-cli, cấu hình, thư mục dữ liệu, web app và MCP server |
| `kiro-desk mcp` | Chạy widget MCP server qua stdio (kiro tự spawn lệnh này) |
| `kiro-desk service install \| uninstall \| status` | Quản lý systemd user service |

Agent `kiro-desk` được cấp sẵn widget tools. Để gắn cho agent khác:

```bash
kiro-cli mcp add --name kiro-desk --agent <agent> --command kiro-desk --args mcp
```

## Ứng dụng Desktop

Tải bộ cài độc lập cho macOS (`.dmg` / `.zip`), Linux (`.AppImage` / `.deb`) hoặc Windows (`.msi` / `.exe`) — cũng như binary CLI Rust độc lập `kiro-desk` — tại [GitHub Releases](https://github.com/luandnh/kiro-desk/releases). Cả phiên bản Electron (nhúng runtime Node 24) và phiên bản Tauri v2 (nhúng backend Rust native) đều tự động đăng nhập cục bộ, tiếp tục chạy tác vụ ở khay hệ thống (system tray / menu bar) khi đóng cửa sổ, hỗ trợ thông báo gốc và chọn thư mục của hệ điều hành.

Trên macOS, bản build chưa ký có thể bị Gatekeeper chặn. Chạy lệnh sau một lần sau khi chép vào `/Applications`:

```bash
xattr -cr "/Applications/Kiro Desk.app"
```

Chạy hoặc đóng gói ứng dụng Desktop (Electron) từ mã nguồn:

```bash
npm run dev:desktop       # build và khởi chạy ứng dụng desktop Electron cục bộ
npm run package:desktop   # đóng gói bộ cài Electron vào desktop/release/
```

Chạy hoặc đóng gói ứng dụng Desktop native Tauri v2 từ mã nguồn (yêu cầu Rust >= 1.85 qua `rustup`, Tauri v2 CLI và các thư viện WebKitGTK trên Linux bên dưới):

```bash
cargo install tauri-cli --version "^2"
npm run dev:tauri         # build web UI và khởi chạy ứng dụng desktop Tauri v2
npm run build:tauri       # đóng gói bộ cài native vào target/release/bundle/
```

Trên Linux, cài đặt các thư viện hệ thống WebKitGTK / Tauri v2 trước khi build:

```bash
sudo apt-get install -y libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config
```

## Cấu hình

Cấu hình lưu tại `~/.config/kiro-desk/config.json` (quyền `0600`). Một số tùy chọn có thể ghi đè bằng biến môi trường khi khởi chạy.

| Config key | Biến môi trường | Mặc định | Mô tả |
|---|---|---|---|
| `host` | `KIRO_DESK_HOST` | `0.0.0.0` | Địa chỉ bind |
| `port` | `KIRO_DESK_PORT` | `4319` | Cổng server |
| `token` | `KIRO_DESK_TOKEN` | _(tự sinh)_ | Token đổi lấy cookie theo từng thiết bị |
| `kiroBin` | `KIRO_DESK_KIRO_BIN` | `kiro-cli` | Đường dẫn tới `kiro-cli` |
| `defaultCwd` | | cwd | Thư mục làm việc cho chat mới |
| `defaultAgent` | | `kiro-desk` | Agent mặc định khi `chat.defaultAgent` của kiro chưa đặt |
| `fileRoot` | | `/` | Thư mục gốc giới hạn file browser và projects |
| `kiroSessionsDir` | | `~/.kiro/sessions` | Thư mục lưu session của kiro |
| `maxLiveSessions` | | `6` | Số process kiro chạy đồng thời tối đa |
| `maxUploadBytes` | | `104857600` | Dung lượng upload tối đa (byte) |
| _(chỉ env)_ | `KIRO_DESK_DATA_DIR` | `~/.kiro-desk` | Nơi lưu `kiro-desk.db` và uploads |
| _(chỉ env)_ | `KIRO_DESK_WEB_DIST` | cạnh bundle | Thư mục web app đã build |

Nếu dùng ngoài mạng LAN, hãy đặt reverse proxy TLS phía trước hỗ trợ WebSocket upgrade với read timeout dài. PWA bắt buộc chạy qua HTTPS.

## Bảo mật

Kiro Desk tự động cho phép (một lần) mọi tool call mà kiro yêu cầu quyền, vì vậy quyền truy cập Kiro Desk tương đương quyền shell trên máy. Các rule deny của kiro vẫn được áp dụng và không lưu rule "always allow". Access token chỉ lưu dạng hash và `/api/login` có giới hạn số lần thử sai. Xem thêm [SECURITY.md](https://github.com/luandnh/kiro-desk/blob/main/SECURITY.md).

## Phát triển

```bash
npm install
KIRO_DESK_TOKEN=dev npm run dev   # chạy song song dev server và web
npm run typecheck                 # kiểm tra type tất cả workspace
npm test                          # chạy unit test và DOM test
npm run build                     # build shared, web và bundle server
npm run e2e                       # chạy test end-to-end replay
```

### Backend Rust & Tauri v2

Yêu cầu [`rustup`](https://rustup.rs/) (Rust >= 1.85, edition 2024), `cargo install tauri-cli --version "^2"`, và trên Linux cần các gói WebKitGTK ở mục trên (`libwebkit2gtk-4.1-dev libappindicator3-dev librsvg2-dev patchelf libssl-dev pkg-config`).

```bash
npm run test:rust                         # chạy tắt cho `cargo test --workspace`
cargo test --workspace                    # chạy unit test và integration test Rust
cargo build --release --bin kiro-desk     # build binary CLI/server Rust độc lập
npx tsx --test tests/rust-parity.test.ts  # chạy bộ test đối chiếu HTTP/WS với binary Rust
npm run dev:tauri                         # khởi chạy ứng dụng desktop Tauri v2 ở chế độ dev
npm run build:tauri                       # đóng gói bộ cài desktop Tauri v2
```

Cấu trúc workspace:
- `shared/` — kiểu dữ liệu giao thức và DTO dùng chung
- `web/` — frontend React 19 + Zustand 5 + Vite 8
- `server/` — backend Fastify 5 + WebSocket và CLI
- `desktop/` — ứng dụng desktop Electron độc lập và cấu hình đóng gói
- `crates/` — backend Rust native (`kiro-desk-core`, `kiro-desk-mcp`, `kiro-desk-server`, `kiro-desk-cli`)
- `src-tauri/` — ứng dụng desktop native Tauri v2

## Ghi nhận

Kiro Desk được phát triển tiếp từ [casper](https://github.com/joeyshi12/casper) của Joey Shi, bổ sung thêm các tính năng mới và thiết kế lại giao diện.

## Giấy phép

MIT. Xem [LICENSE](https://github.com/luandnh/kiro-desk/blob/main/LICENSE).
