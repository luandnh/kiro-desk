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

Workspace desktop native cho [`kiro-cli`](https://kiro.dev) thông qua Agent Client Protocol (ACP), kèm client web/PWA đồng hành. Bắt đầu một tác vụ Kiro dài và nó vẫn chạy phía server; khi kết nối lại, client tự động replay chính xác phần bị lỡ. Kiro Desk là một Operator's Console: transcript là work log, workspace là khung, và mono là tiếng nói của máy.

<p align="center">
<img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/demo.gif" alt="Kiro Desk demo" width="100%"/>
</p>

## Vì sao chọn Kiro Desk

- **Ưu tiên ứng dụng Desktop.** App native Tauri v2 cho macOS, Linux và Windows là bản build chính: backend Rust chạy in-process (không cần Node.js runtime), tray giữ tác vụ sống khi đóng cửa sổ, còn thông báo, cửa sổ xem trước file, chọn thư mục và cập nhật đều là native.
- **Không mất tác vụ dài.** Đóng cửa sổ hay tab, mất Wi-Fi, đổi thiết bị. Tác vụ vẫn chạy trên server và client replay phần bị lỡ.
- **Dùng Kiro ở mọi nơi.** Cùng server và client web/PWA là bạn đồng hành cho điện thoại, máy tính bảng hay laptop khác trong mạng.
- **Là workspace, không chỉ là chat.** Thanh trạng thái 52px cho biết thư mục làm việc, nhánh Git, agent, model và mức dùng context; split view giữ hai chat cạnh nhau; xem trước file neo bên cạnh chat hoặc mở cửa sổ riêng.
- **Thấy agent đang làm gì.** Nhóm tool call, transcript subagent, Agent Office trực tiếp và terminal tích hợp cho thấy công việc đang diễn ra.

## Tính năng nổi bật

### Tác vụ dài không bị gián đoạn khi mất kết nối
Gửi prompt, đóng cửa sổ hoặc tab giữa chừng, mở lại: transcript bắt kịp đúng chỗ đang dở. Trong ứng dụng desktop, tray giữ Kiro Desk chạy tiếp khi cửa sổ đã đóng.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/reconnect.gif" alt="Mất kết nối và replay" width="85%"/></p>

### Chats, projects và thanh icon rail
Tìm kiếm, đổi tên, ghim, lưu trữ và nhóm theo ngày; mỗi chat có icon riêng. Branch từ bất kỳ lượt nào, sửa tin nhắn hoặc xuất sang Markdown. Nhóm chat theo thư mục project, và tiếp tục các session tạo từ terminal hoặc Kiro IDE trong External sessions. Thanh icon rail 48px ở sidebar mở Chats, Search, Activity, Analytics, Office và External sessions, với Settings và nút đổi theme ở cuối; thanh này vẫn hiển thị khi danh sách chat thu gọn, còn trên điện thoại sidebar vẫn là drawer. Glyph trạng thái trực tiếp đánh dấu chat đang chạy, đang chờ lựa chọn hoặc quyền, hoặc đã dừng/lỗi. Bôi đen văn xuôi trong transcript để copy hoặc trích dẫn thẳng vào ô nhập prompt, còn header lượt hiển thị như work log (`you · HH:MM`, `kiro · <model> · HH:MM`) trong khi tin nhắn người dùng vẫn là bubble căn phải.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/chats.gif" alt="Chats, projects, icon rail và glyph trạng thái" width="85%"/></p>

### Thanh trạng thái workspace, các tab, preview dock và @ mentions
Header chat 52px là thanh trạng thái workspace: cwd, nhánh Git, agent, model và vòng context. Từng đoạn deep-link tới tab tương ứng (Files, Changes, Config), mỗi đoạn có thể ẩn/hiện riêng theo trình duyệt, và trên điện thoại thanh thu lại còn cwd và vòng context. Bảng aside gồm các tab Files, Changes, Artifacts, Workflow và Config: xem lại Git để stage, unstage, discard và commit diff, còn Artifacts gom widget, sơ đồ Mermaid và file đã chạm tới. Xem trước file neo cạnh chat với chiều rộng kéo được và được ghi nhớ, hoặc tách hẳn ra cửa sổ riêng: cửa sổ con native trong ứng dụng desktop, popup trình duyệt có kích thước cố định trên web. Bôi đen code trong xem trước để chèn `@path#Lstart-Lend` vào ô nhập prompt (Ask Kiro), kéo file hoặc thư mục vào thành context pill, và nhắc tới cả thư mục workspace lẫn file bằng `@` kèm gợi ý.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workspace.gif" alt="Thanh trạng thái workspace, các tab, preview dock và @ mentions" width="85%"/></p>

### Terminal
Terminal tích hợp chạy một PTY ngay trong panel của chat, bật/tắt bằng `` Ctrl+` ``. Output được gom phía server và batch thành một lần ghi mỗi frame animation, hiển thị bằng `@xterm/addon-webgl` với fallback DOM tự động.

### Split view, duyệt quyền và phím tắt
Split view đặt hai chat cạnh nhau trên desktop (từ 1024px trở lên): bật/tắt bằng `Cmd/Ctrl+\` hoặc chọn **Split right** từ menu ⋮ của hàng chat trong sidebar. Pane thứ hai là snapshot chỉ-đọc, vì Kiro Desk điều khiển một session chạy trực tiếp tại một thời điểm; menu pane của nó cho phép thay bằng chat mới (**Replace with new chat**) hoặc gỡ khỏi split (**Remove from split**). Duyệt quyền tool và trả lời `show_choice` ngay trên trang Activity, xếp hàng prompt nối tiếp khi lượt đang chạy (`Cmd/Ctrl+Enter`), tạo Temporary chat không lưu vào sidebar, xem lại lịch sử prompt bằng `↑`/`↓`, và thao tác nhanh bằng command palette (`Cmd/Ctrl+K`) và phím tắt (`?`). Mở trang tổng quan project để xem danh sách chat, thống kê sử dụng 30 ngày và chỉnh sửa trực tiếp `AGENTS.md` hoặc `.kiro/steering/*.md`.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/workflow.gif" alt="Split view, duyệt quyền tập trung, hàng đợi prompt và phím tắt" width="85%"/></p>

### Hiển thị phong phú và work log
Markdown, LaTeX, sơ đồ Mermaid, code highlight, nhóm tool call, transcript subagent, widget tương tác inline (`show_widget`) và lựa chọn nhanh (`show_choice`). Transcript là một work log: header lượt dạng mono với đường kẻ mảnh, bubble người dùng căn phải, các hàng compaction, kết thúc lượt và bị ngắt theo kiểu log, cùng dải hoạt động đang chạy (activity ticker) phía trên ô nhập prompt trong một ô cố định.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/rendering.gif" alt="Hiển thị phong phú, tool call và transcript work log" width="85%"/></p>

### Agent Office
Theo dõi và tương tác trực tiếp với các agent trong một văn phòng pixel-art 16-bit 2.5D vẽ tay: không gian diorama ấm áp chia 4 khu chức năng rõ ràng (Work Zone với cụm bàn làm việc 2.5D, Meeting Corner với bảng trắng và bàn họp nhanh, quầy Pantry & Coffee Bar, cùng khu Lounge + góc tủ Server) có Y-sorting động, bóng đổ tiếp xúc và dàn nhân vật chibi 24×28 ghép từ 12 lớp đi kèm avatar SVG pixel sắc nét ở danh sách bên dưới. Agent chính đeo tai nghe tại bàn lead còn các subagent có trang phục theo vai trò và tự di chuyển dọc hành lang giữa các trạm; các agent giật mình (`!`) chào khi bạn bước vào, hiện tooltip vai trò/trạng thái khi hover và vẫy tay kèm confetti cùng lời thoại theo ngữ cảnh khi bấm vào. Bạn cũng có thể bấm trực tiếp vào đồ vật trong phòng—chuyển ánh sáng **Ngày / Hoàng hôn / Đêm** qua cửa sổ lớn, gõ cửa phòng, pha espresso hay chạy đèn chẩn đoán tủ server. Sân khấu vẽ ở tỉ lệ pixel nguyên cho nét sắc nét và ghi nhớ chiều rộng theo trình duyệt. Mở **Agent office** từ header chat để xem một session, hoặc **Office** trên icon rail để xem mọi session đang chạy trong các phòng mini. Mỗi view có công tắc riêng trong **Settings → General → Agent office**.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/office.gif" alt="Agent Office" width="85%"/></p>

### Model, effort và agent cho từng chat
Chọn model, effort và agent riêng cho mỗi chat, theo dõi context usage và credits trực tiếp, kể cả vòng context trên thanh trạng thái.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/model-picker.gif" alt="Chọn model, effort và agent" width="85%"/></p>

### Settings, kiểu chữ và theme
Tìm kiếm settings trên mọi tab, kèm nhãn phạm vi (`all devices`, `this browser`, `this device`). Quản lý mặc định của kiro, MCP servers, skills và thiết bị đã đăng nhập (trên web; ẩn trong ứng dụng desktop vì đây là app một người dùng). Chế độ sáng, tối hoặc theo hệ thống, cột chat tiêu chuẩn hoặc rộng, và tùy chọn Font: **System** dùng font hệ thống macOS San Francisco theo mặc định, cùng các stack cục bộ **Rounded**, **Serif** và **Mono**; không tải font nào từ mạng. Trên desktop, **Settings → Desktop** gồm launch at login, confirm before quitting, close to tray, LAN access, thông báo native (bật/tắt, quyền và **Send test**) và app updates. Client web/PWA là bản đồng hành, cài được lên desktop và màn hình chính.

<p align="center"><img src="https://raw.githubusercontent.com/luandnh/kiro-desk/main/assets/gifs/settings.gif" alt="Settings, kiểu chữ và theme" width="85%"/></p>

## Bắt đầu nhanh

**Ứng dụng Desktop (khuyên dùng — bản build chính, không cần Node.js):** tải bộ cài native Tauri v2 cho macOS (`.dmg`), Linux (`.AppImage` / `.deb`) hoặc Windows (`.msi` / `.exe`) tại [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest).

CLI độc lập và client web/PWA bên dưới là bản đồng hành: CLI có thể chạy cùng server đó ở foreground hoặc như một user service, và bất kỳ trình duyệt nào trong mạng của bạn đều kết nối tới được.

**Homebrew (macOS / Linux):**

```bash
brew install --cask luandnh/tap/kiro-desk   # ứng dụng Desktop macOS
brew install luandnh/tap/kiro-desk          # binary CLI Rust độc lập
```

**Cài nhanh bằng 1 dòng lệnh (macOS / Linux):**

```bash
# Cài binary CLI Rust độc lập `kiro-desk`
curl -fsSL https://raw.githubusercontent.com/luandnh/kiro-desk/main/scripts/install.sh | sh

# macOS: cài cả CLI lẫn Kiro Desk.app vào /Applications
curl -fsSL https://raw.githubusercontent.com/luandnh/kiro-desk/main/scripts/install.sh | sh -s -- --app
```

Cần [`kiro-cli`](https://kiro.dev) 3.x đã cài và đăng nhập.

## Cài đặt & Chạy

Yêu cầu [`kiro-cli`](https://kiro.dev) 3.x đã cài và đăng nhập.

### CLI độc lập

Cài binary Rust dựng sẵn qua `install.sh` ở trên, tải `kiro-desk-<os>-<arch>` từ [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest), hoặc dùng mẫu Homebrew Tap tại [`packaging/homebrew/`](https://github.com/luandnh/kiro-desk/tree/main/packaging/homebrew):

```bash
kiro-desk                  # chạy server ở foreground và in access token
kiro-desk service install  # tùy chọn: cài thành systemd (Linux) hoặc launchd (macOS) user service
```

| Lệnh | Mô tả |
|---|---|
| `kiro-desk start` | Chạy server ở foreground (mặc định) |
| `kiro-desk token` | In access token hiện tại |
| `kiro-desk reset-token [value]` | Đặt token mới và đăng xuất tất cả thiết bị |
| `kiro-desk doctor` | Kiểm tra kiro-cli, cấu hình, thư mục dữ liệu, web app và MCP server |
| `kiro-desk mcp` | Chạy widget MCP server qua stdio (kiro tự spawn lệnh này) |
| `kiro-desk service install \| uninstall \| status` | Quản lý systemd / launchd user service |

Agent `kiro-desk` được cấp sẵn widget tools. Để gắn cho agent khác:

```bash
kiro-cli mcp add --name kiro-desk --agent <agent> --command kiro-desk --args mcp
```

## Ứng dụng Desktop

Tải bộ cài native Tauri v2 độc lập cho macOS (`.dmg`), Linux (`.AppImage` / `.deb`) hoặc Windows (`.msi` / `.exe`) tại [GitHub Releases](https://github.com/luandnh/kiro-desk/releases/latest). Ứng dụng desktop là vỏ hoàn chỉnh: nhúng trực tiếp backend Rust in-process (không cần Node.js runtime), tự động đăng nhập cục bộ, giữ tác vụ chạy tiếp trong system tray khi đóng cửa sổ, gửi thông báo native (**Settings → Desktop → Notifications**: bật/tắt, trạng thái quyền và **Send test**; thẻ push của trình duyệt bị ẩn trên desktop), mở preview file tách riêng trong cửa sổ con native (client web fallback sang popup trình duyệt có kích thước cố định), chọn thư mục bằng hộp thoại native, có thể bật LAN access để điện thoại và máy tính bảng cùng Wi-Fi kết nối bằng access token, ẩn danh sách thiết bị đăng nhập vì đây là app cục bộ một người dùng, và kiểm tra cập nhật từ GitHub Releases (**Settings → Desktop → App updates** hoặc **Tray → Check for Updates…**). Settings desktop còn có launch at login, confirm before quitting và close to tray. Thao tác maximize được gom về tiêu đề chat, đã bỏ double-click trên titlebar và nút maximize cửa sổ. Service worker của PWA không chặn đường bootstrap và preview của desktop, nên khi tách preview ra cửa sổ riêng nó mở đúng cửa sổ preview thay vì quay lại vỏ app.

Trên macOS, bản build chưa ký tải thủ công có thể bị Gatekeeper chặn (`install.sh --app` tự động gỡ giúp bạn). Chạy lệnh sau một lần sau khi chép vào `/Applications`:

```bash
xattr -cr "/Applications/Kiro Desk.app"
```

### Tự động cập nhật có chữ ký (`tauri-plugin-updater`)

Ứng dụng tự kiểm tra `https://github.com/luandnh/kiro-desk/releases/latest/download/latest.json` khi đã cấu hình khóa công khai trong `src-tauri/tauri.conf.json` (`plugins.updater.pubkey`) và secret `TAURI_SIGNING_PRIVATE_KEY` trên GitHub Actions; với bản build chưa ký, ứng dụng tự fallback sang GitHub Releases API để thông báo phiên bản mới và mở trang tải về.

Chạy hoặc đóng gói ứng dụng Desktop native Tauri v2 từ mã nguồn (yêu cầu Rust >= 1.85 qua `rustup`, Tauri v2 CLI và các thư viện WebKitGTK trên Linux bên dưới):

```bash
cargo install tauri-cli --version "^2"
npm run dev:tauri         # build web UI và khởi chạy ứng dụng desktop Tauri v2
npm run build:tauri       # đóng gói bộ cài native vào target/release/bundle/
```

Các lệnh của app Tauri v2 được khai báo trong app manifest và capability permissions (`src-tauri/build.rs` và `src-tauri/capabilities/`), bao gồm các lời gọi bridge từ remote origin như maximize và Desktop settings; đây là phần build plumbing nên người dùng không cần thao tác gì.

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
KIRO_DESK_TOKEN=dev npm run dev   # chạy song song backend Rust và dev server web
npm run typecheck                 # kiểm tra type các workspace TS
npm test                          # chạy web DOM test và bộ test đối chiếu Rust
npm run build                     # build shared và bundle web (web/dist)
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
- `crates/` — backend Rust native (`kiro-desk-core`, `kiro-desk-mcp`, `kiro-desk-server`, `kiro-desk-cli`)
- `src-tauri/` — ứng dụng desktop native Tauri v2

Design tokens và quy ước UI được ghi tại [DESIGN.md](https://github.com/luandnh/kiro-desk/blob/main/DESIGN.md) và [PRODUCT.md](https://github.com/luandnh/kiro-desk/blob/main/PRODUCT.md). Kiến trúc và hướng dẫn phát triển nằm trong [AGENTS.md](https://github.com/luandnh/kiro-desk/blob/main/AGENTS.md).

## Ghi nhận

Kiro Desk được phát triển tiếp từ [casper](https://github.com/joeyshi12/casper) của Joey Shi, bổ sung thêm các tính năng mới và thiết kế lại giao diện.

## Giấy phép

MIT. Xem [LICENSE](https://github.com/luandnh/kiro-desk/blob/main/LICENSE).
