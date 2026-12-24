# Esu IDE: phương án xây dựng

Ngày lập: 2026-12-23. Trạng thái: bản chạy được đầu tiên, xem bảng dưới.

### Đã có và chưa có

| Phần | Tình trạng |
|---|---|
| Nhiều dự án, explorer, tab, lưu, mở nhanh, bảng lệnh, tìm kiếm | Chạy được |
| Terminal, task (`package.json`, `Makefile`...) | Chạy được |
| Git: stage theo file và theo đoạn, commit, diff; danh sách nhánh (tạo, chuyển, gộp, xoá), graph mọi nhánh, chi tiết và diff của từng commit | Chạy được |
| Language server | Đã thử với clangd. 12 server còn lại có cấu hình nhưng chưa thử |
| Debug | Đã thử với lldb-dap (C). Python cần cài debugpy, chưa thử |
| Claude Code theo tài khoản: xin quyền, câu hỏi nhiều lựa chọn, duyệt kế hoạch, model, mức suy nghĩ, chế độ quyền, đính kèm, `/` và `@`, lịch sử, đánh dấu, quay lại code và hội thoại, MCP | Chạy được |
| Kết nối, đăng nhập, ngắt tài khoản Claude bằng tay trong Cài đặt; IDE không tự thêm tài khoản | Chạy được |
| Claude Code: ghi âm, hẹn giờ gửi, tự đổi model khi bị chặn | Chưa làm |
| CVE: OSV, CVE List, KEV, EPSS; tự cập nhật theo giờ, quét lại và báo lỗ hổng mới | Chạy được |
| Quét mã nguồn theo OWASP Top 10 | Chạy được, kết quả ở trang riêng, bấm để mở đúng dòng. Semgrep đi kèm app (chip Apple), bộ luật tải từ semgrep.dev ở lần quét đầu |
| Tìm khoá bị lộ | Chạy được, kết quả ở trang riêng. Gitleaks đi kèm app |
| Tìm mã độc | Chạy được cho cả dự án, một commit, một nhánh hoặc pull request. YARA-X đi kèm app, luật GuardDog tải mỗi ngày, gói độc hại lấy từ mã `MAL-` của OSV |
| Cập nhật engine CVE độc lập với IDE, qua marketplace | Chạy được với marketplace thử trên máy |
| Tổng quan, tiến trình và RAM, ngủ và thức | Chạy được |
| Gõ tiếng Việt bằng bộ gõ (Telex, VNI) | Đã viết, chưa thử bằng tay |
| Extension WASM, marketplace, SDK Rust | Chạy được. Xem [MARKETPLACE-API.md](MARKETPLACE-API.md) và [EXTENSIONS.md](EXTENSIONS.md) |
| Kết nối Claude Desktop qua MCP | Server đã thử qua stdio; chưa thử trong Claude Desktop thật |
| Tiếp tục phiên trong Claude Desktop | Đã viết, chưa thử |
| Giao diện tiếng Việt và tiếng Anh, thêm ngôn ngữ và bộ màu bằng extension | Chạy được |
| Brain: ghi nhớ chung giữa các repo | Đang bàn |

Đóng gói: `scripts/bundle.sh` tạo `target/Esu IDE.app`.

RAM đo ngày 2026-12-23: cửa sổ bản đóng gói 77 MB lúc mới mở với 2 dự án thử (1 đang ngủ), 137 MB khi mở 12 dự án thật; clangd khoảng 20 MB cho dự án C nhỏ; Claude Code khoảng 50 MB lúc chờ.

## 1. Mục tiêu

Một cửa sổ chứa nhiều dự án, thao tác như VS Code, mỗi dự án gắn một tài khoản Claude. Dự án không dùng tới thì "ngủ" và trả lại RAM.

Mốc so sánh, đo ngày 2026-12-23 với 6 cửa sổ VS Code, tổng 19,8 GB:

| Phần | RAM | Esu IDE xử lý được không |
|---|---|---|
| Giao diện, GPU, extension host, tiến trình phụ | ~13,2 GB | Có: một tiến trình native, không Electron, không Node host |
| gopls, tsserver | ~4,5 GB | Một phần: chương trình ngoài, viết IDE bằng Rust không làm chúng nhẹ đi. Chỉ giảm bằng cách tắt khi không dùng |
| Claude Code, MCP | ~2,2 GB | Một phần: dừng phiên rảnh, mở lại bằng `--resume` |

Vì vậy tính năng quan trọng nhất là **cơ chế ngủ và ngân sách RAM**, không phải bản thân ngôn ngữ Rust.

### Ngân sách RAM (mục tiêu, cần kiểm chứng)

| Trạng thái | Mục tiêu |
|---|---|
| IDE mở 1 dự án, chưa tính language server | < 300 MB |
| Mỗi dự án thức thêm, chưa tính language server | < 100 MB |
| Mỗi dự án ngủ | < 10 MB |
| 6 dự án, 1-2 thức, gồm cả language server và Claude | < 4 GB |

## 2. Quyết định nền tảng

| Hướng | Được | Mất |
|---|---|---|
| **A. GPUI + lõi tự viết (đề xuất)** | GPUI dùng Apache-2.0: được đóng mã nguồn, tự chọn giấy phép. Cơ chế ngủ nằm trong thiết kế từ đầu | Phải tự làm editor, LSP, DAP, Git UI |
| B. Fork Zed | Có sẵn phần lớn tính năng, nhanh hơn nhiều | Các crate chính là GPL-3.0-or-later: phát hành thì phải mở mã nguồn. Phải theo upstream lâu dài |
| C. Tauri + Monaco | Giống VS Code nhất, làm nhanh | Vẫn là webview, trái mục tiêu RAM |

Nếu chấp nhận GPL thì B là đường ngắn nhất. Với A, **không sao chép code từ các crate GPL của Zed** (`editor`, `project`, `dap`, `git_ui`, `terminal`, `lsp`, `rope`, `text`...).

GPUI chưa đạt 1.0, API có thể đổi: khoá phiên bản, và chỉ crate giao diện được phụ thuộc vào GPUI.

## 3. Kiến trúc

```
Esu IDE (1 tiến trình Rust)
├─ UI (GPUI): activity bar, sidebar, tab, panel, status bar
├─ Workspace Manager: N dự án, trạng thái Thức / Nguội / Ngủ
├─ Memory Governor: đo, đặt ngân sách, thu hồi
├─ Editor core: rope + tree-sitter
└─ Supervisor: quản lý mọi tiến trình con, theo từng dự án
     ├─ language server (LSP)      ├─ debug adapter (DAP)
     ├─ terminal (PTY)             ├─ git
     ├─ Claude Code (config riêng) └─ trình quét bảo mật
Extension: WASM sandbox (wasmtime), có giới hạn bộ nhớ
```

| Crate | Việc | Thư viện dự kiến |
|---|---|---|
| `esu-app`, `esu-ui` | Cửa sổ, dock, theme, phím tắt | gpui, gpui-component |
| `esu-editor` | Buffer, highlight, multi-cursor, IME | ropey, tree-sitter |
| `esu-workspace` | Vòng đời dự án, lưu và khôi phục | SQLite |
| `esu-governor` | Đo và thu hồi RAM | API footprint, memory pressure của macOS |
| `esu-lsp`, `esu-dap` | Ngôn ngữ, debug | lsp-types, client DAP tự viết |
| `esu-git` | Status, diff, stage, blame | gix để đọc, `git` CLI để ghi |
| `esu-term` | Terminal | alacritty_terminal |
| `esu-agent` | Nhiều tài khoản Claude | Claude Code CLI hoặc ACP |
| `engines/esu-sec` | Engine CVE, tách riêng khỏi IDE | Binary và phiên bản riêng, dữ liệu OSV, trả JSON |
| `esu-security` | Gọi engine CVE, quét secret và SAST | gitleaks, semgrep |
| `esu-ext` | Extension, marketplace | wasmtime |

## 4. Chống tràn bộ nhớ

**Ba trạng thái dự án**
- **Thức:** đang dùng, đầy đủ tính năng.
- **Nguội** (rảnh ~10 phút): tắt language server, bỏ cây cú pháp và cache.
- **Ngủ** (rảnh ~30 phút hoặc khi thiếu RAM): chỉ giữ danh sách tab, vị trí con trỏ, bố cục trên đĩa.

**Không tự cho ngủ** khi dự án đang debug, Claude đang chạy, hoặc terminal có tiến trình đang chạy. File chưa lưu phải được sao lưu ra đĩa trước.

**Ngân sách**
- Đo footprint thật, không dùng RSS. Trên máy này RSS báo ~1 GB trong khi thực tế là 19,8 GB.
- Vượt ngân sách thì thu hồi theo thứ tự: cache, language server của dự án nguội, phiên Claude rảnh, dự án lâu không dùng.
- macOS không có trần RAM cứng tin cậy cho tiến trình con. IDE phải giám sát và khởi động lại khi vượt ngưỡng; ngoài ra dùng giới hạn riêng của từng công cụ (`GOMEMLIMIT` cho gopls, giới hạn heap cho tsserver).
- Mọi buffer đều có trần: scrollback terminal, log, kết quả tìm kiếm. File lớn mở ở chế độ giản lược.
- Theo dõi file: bỏ qua `node_modules`, `target`, `build`, `.git/objects`.
- Tiến trình con phải bị dọn sạch khi đóng dự án, kể cả MCP server.

**Màn hình "Tiến trình":** RAM/CPU theo từng dự án, kèm nút Ngủ và Dừng.

## 5. Tính năng

### Ngôn ngữ và debug
Không IDE nào hỗ trợ sâu mọi ngôn ngữ, nên chia ba mức:
1. **Nhận diện, tô màu:** mọi ngôn ngữ có grammar tree-sitter; còn lại mở như văn bản.
2. **Gợi ý, lỗi, nhảy tới định nghĩa:** mọi ngôn ngữ có LSP. Đợt đầu: Go, TypeScript/JavaScript, Rust, Dart, Python, PHP.
3. **Debug qua DAP:** đợt đầu Go (delve), Rust/C++ (codelldb), JS/TS (js-debug), Python (debugpy), Dart. Đọc được `launch.json` và `tasks.json` hiện có.

### Tiến độ dự án
Bảng tổng quan mỗi dự án: nhánh, thay đổi chưa commit, commit gần đây, build/test cuối, số lỗi, CVE đang mở, TODO, phiên Claude, RAM.

### Nhiều tài khoản Claude
- Mỗi dự án có một profile trỏ tới một `CLAUDE_CONFIG_DIR`. Ví dụ `.claude-canhan`, `.claude-congty`.
- Tự nhập cấu hình từ `claudeCode.environmentVariables` trong `.vscode/settings.json`.
- Tên tài khoản và màu luôn hiện trên thanh trạng thái để tránh dùng nhầm.
- Dự án chưa gắn tài khoản thì hỏi, không âm thầm dùng mặc định.

Ràng buộc từ chính sách Anthropic:
- Chạy bản Claude Code gốc, không chỉnh sửa. Đăng nhập qua luồng của Anthropic.
- IDE **không đọc, lưu hay trung chuyển token**.
- Không dùng tên hoặc logo Claude trong tên sản phẩm hay tính năng.
- Nếu phát hành kèm sẵn Claude Code thì phải theo Commercial Terms. Bản đầu nên dùng bản người dùng tự cài.

Rủi ro cần thử: có báo cáo các phiên song song ghi đè token trong Keychain macOS; đã được đánh dấu xử lý nhưng chưa xác minh.

### Kết nối Claude Desktop
Lõi vẫn là Claude Code CLI; Desktop là phần phụ. Lý do: `CLAUDE_CONFIG_DIR` của Desktop đặt chung cho cả app (đổi phải mở lại app), và Desktop không có `--print` / `--output-format` để IDE lấy luồng trả lời.

- **IDE sang Desktop:** nút "Mở trong Claude Desktop", chạy `claude --desktop --resume <session-id>`. Cần đăng nhập bằng gói Claude và Claude Code từ v2.1.285. Phải dừng phiên trong IDE trước.
- **Desktop sang IDE:** dùng `/resume` trong Desktop để mở phiên CLI. Vẫn là cùng một phiên, nên IDE mở lại được sau đó.
- **MCP server của Esu IDE:** chạy cục bộ, cho Claude ở CLI và Desktop đọc lỗi, CVE, trạng thái Git và debug. Mặc định chỉ đọc, giới hạn theo từng dự án.
- **Điện thoại, trình duyệt:** dùng Remote Control của Claude Code.
- **Tài khoản:** chỉ bật nút chuyển phiên khi Desktop dùng cùng tài khoản với dự án. Chưa rõ Desktop xử lý phiên nằm ngoài config mặc định ra sao, cần thử ở giai đoạn 0.

### Git
Status, stage theo hunk, commit, branch, stash, diff cạnh nhau và diff nội tuyến, blame, xử lý xung đột, worktree. Thay đổi do Claude tạo cũng đi qua màn hình diff này.

### Lỗi và CVE
1. **Quét bằng công cụ xác định:** `esu-sec` (lockfile), govulncheck (Go), gitleaks (secret), semgrep (lỗi trong code). Chạy khi lockfile đổi, theo lịch, hoặc bấm tay.
2. **Claude phân tích:** lỗ hổng có thật sự bị gọi tới không, mức ưu tiên, cách sửa. Dùng đúng tài khoản của dự án.
3. **Sửa:** Claude làm trong git worktree riêng, chạy test, hiện diff, bạn duyệt rồi mới gộp.

#### Engine CVE `esu-sec`
- Là chương trình riêng ở `engines/esu-sec`, có phiên bản và nhịp phát hành riêng. IDE chỉ gọi lệnh và đọc JSON, có trường `protocol` để kiểm tương thích.
- Khớp ngoại tuyến trên máy, nên tên thư viện của dự án không bị gửi ra ngoài.
- Loại lockfile chưa đọc được phải báo rõ, không im lặng bỏ qua.

| Nguồn | Dùng để | Tình trạng |
|---|---|---|
| OSV | Khớp thư viện và phiên bản | Đã chạy với Go, npm, crates.io, PyPI, Packagist, Pub |
| CVE List của CVE Program | Cảnh báo sớm khi OSV chưa có bản ghi (30 ngày gần nhất) | Đã chạy |
| CISA KEV | Đánh dấu CVE đang bị khai thác | Đã chạy, lấy từ kho GitHub chính thức của CISA |
| FIRST EPSS | Xếp ưu tiên theo xác suất bị khai thác | Đã chạy |
| Cloudflare Zero Wire | Bản phân tích và hành động nên làm theo CVE | Tuỳ chọn, cần token Cloudflare của người dùng (quyền Radar Read); chưa thử với token thật |

Cảnh báo sớm phải tách khỏi kết quả đã khớp chính xác, vì CVE List thường không ghi tên gói và khoảng phiên bản theo chuẩn của trình quản lý gói.

Trang CVE của Cloudflare Radar (https://radar.cloudflare.com/zero-wire/cves) tổng hợp từ NVD, CVE List, KEV và EPSS. Engine lấy thẳng nguồn gốc, dùng trang này để đối chiếu: trang chặn công cụ tự động, feed chỉ có 100 CVE mới nhất, và dữ liệu Radar API theo giấy phép CC BY-NC 4.0 (không dùng thương mại).

CVE phải đến từ cơ sở dữ liệu, không để AI tự nêu mã. Bước phân tích chỉ có quyền đọc, vì nội dung repo có thể chứa chỉ dẫn độc hại. Tự động gọi Claude mặc định tắt để không tốn hạn mức.

### Giống VS Code
- Bố cục: activity bar, sidebar, tab, split, panel dưới, status bar.
- Phím tắt mặc định của VS Code; nhập được `keybindings.json`, theme, snippet, các thiết lập phổ biến.
- Command Palette, Quick Open, tìm toàn dự án, multi-cursor, minimap, breadcrumb.
- Dùng icon và tên riêng, không sao chép tài sản thương hiệu của Microsoft.

### Extension và marketplace riêng
- Extension có code chạy bằng WASM, khai báo quyền (file, mạng, tiến trình), có trần bộ nhớ, chỉ nạp khi cần.
- Marketplace đợt đầu: index tĩnh + gói có chữ ký và checksum. Khi có người đăng ngoài mới cần backend, tài khoản và kiểm duyệt.
- Có API công khai và CLI `esu ext publish`.

**Giới hạn cần chấp nhận:** extension VS Code viết bằng JavaScript sẽ không chạy. Muốn chạy phải có Node extension host, đúng phần đang tốn 4,5 GB. Theme, snippet và grammar thì nhập được, tuỳ giấy phép từng gói. Marketplace của Microsoft chỉ cho dùng với sản phẩm của họ, nên nguồn ngoài hợp lệ là Open VSX.

## 6. Lộ trình

Mỗi giai đoạn chỉ qua khi đạt tiêu chí.

| GĐ | Nội dung | Tiêu chí qua |
|---|---|---|
| **0. Thử rủi ro** | Cửa sổ GPUI có editor thô, gõ tiếng Việt, 2 tài khoản Claude song song, chuyển phiên CLI ↔ Desktop với tài khoản khác mặc định, đo RAM. So với Zed trên cùng dự án | Telex/VNI gõ đúng; 2 tài khoản không đè nhau; < 300 MB. Không đạt thì xem lại hướng A/B |
| **1. Dùng được hằng ngày** | Editor, cây thư mục, tab, tìm kiếm, terminal, nhiều dự án, ngủ/thức, bảng tiến trình | Mở 6 dự án thật; dự án ngủ < 10 MB; không mất file chưa lưu |
| **2. Claude và Git** | Profile tài khoản, chat, duyệt diff, Git đầy đủ, nút mở trong Claude Desktop, Remote Control | Làm trọn một ngày với 3 tài khoản, không cần VS Code cho Git và Claude |
| **3. Ngôn ngữ và debug** | LSP, DAP, tasks | Debug được dự án Go, TS và Rust; 6 dự án < 4 GB |
| **4. Bảo mật** | Quét, phân tích, sửa trong worktree, MCP server của Esu IDE | Tìm đúng các CVE cài sẵn trong repo mẫu |
| **5. Extension** | WASM API, marketplace, ký gói | Extension mẫu cài, chạy, gỡ được; vượt trần RAM thì bị dừng |

Claude và Git đi trước LSP vì đó là phần bạn dùng nhiều nhất và IDE khác làm chưa tốt; trong lúc đó VS Code vẫn dùng để debug.

Bản đầu **chỉ hỗ trợ macOS Apple Silicon**. Remote SSH, notebook và cộng tác thời gian thực để sau.

Kiểm tra tự động mỗi lần thay đổi: benchmark RAM khi mở 1 và 6 dự án, độ trễ gõ phím, và mở/đóng dự án 100 lần để bắt rò rỉ. Vượt ngân sách thì coi như lỗi.

## 7. Rủi ro lớn nhất

1. **Editor khó hơn vẻ ngoài:** IME, undo, file lớn, chữ rộng. Vì vậy giai đoạn 0 thử phần này trước.
2. **"Không khác gì VS Code" là đích di động:** chốt danh sách thao tác hay dùng thay vì chạy theo toàn bộ.
3. **Language server vẫn nặng:** một dự án Go lớn đang thức vẫn có thể tốn hơn 1,5 GB.
4. **Phụ thuộc Claude Code CLI:** giao thức có thể đổi, nên cô lập trong `esu-agent` và kiểm tra phiên bản.

## 8. Chuẩn bị

- Máy chưa có Rust: cần cài `rustup`. Xcode 26.6 đã có.
- Khởi động lại máy trước khi build: swap gần cạn, biên dịch Rust sẽ rất chậm.
- Thư mục chưa phải git repo: cần `git init`.

## Nguồn

- GPUI: https://zed.dev/blog/gpui-own-repository
- gpui-component: https://github.com/longbridge/gpui-component
- Giấy phép Zed: https://github.com/zed-industries/zed
- Chính sách Claude Code: https://code.claude.com/docs/en/legal-and-compliance
- Claude Desktop: https://code.claude.com/docs/en/desktop
- Remote Control: https://code.claude.com/docs/en/remote-control
- Lỗi Keychain nhiều tài khoản: https://claudeissues.com/issue/70697-bug-claude-config-dir-does-not-isolate-macos-keychain-credentials-per-config-dir
- Điều khoản Marketplace Microsoft: https://www-1.nuget.org/policies/Terms
- Open VSX: https://github.com/eclipse-openvsx/openvsx
- ACP cho Rust: https://docs.rs/agent-client-protocol
- OSV-Scanner: https://github.com/google/osv-scanner
