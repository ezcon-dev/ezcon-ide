# Esu IDE

[English](README.md)

Trình soạn mã cho người mở nhiều dự án cùng lúc. Một cửa sổ chứa tất cả, dự án không dùng tới thì ngủ và trả lại RAM, mỗi dự án dùng được một tài khoản Claude riêng.

Viết bằng Rust trên [GPUI](https://www.gpui.rs). Không Electron: trình soạn mã và mọi thứ quanh nó đều vẽ native. Trang web bạn mở thì dùng khung web có sẵn của hệ điều hành.

![Esu IDE đang mở một dự án](docs/images/screenshot.png)

> **Bản đầu.** macOS được thử nhiều nhất. Bản Linux và Windows mới hơn. Nếu gặp lỗi, hãy [báo cho chúng tôi](https://github.com/ezcon-dev/ezcon-ide/issues).

## Làm được gì

- **Nhiều dự án, một cửa sổ.** Bấm một cái là chuyển. Dự án rảnh sẽ nguội rồi ngủ: language server và tiến trình của nó dừng lại, còn tab, vị trí con trỏ và chữ chưa lưu được giữ trên đĩa. Bạn đặt ngân sách RAM.
- **Hiểu mã mà không cần cài gì.** Tô màu, nhắc lệnh, báo lỗi khi đang gõ, tìm mọi nơi dùng và đổi tên trên cả dự án đều chạy không cần language server. Máy có sẵn rust-analyzer, gopls… thì Esu IDE dùng thêm.
- **Đọc được tài liệu, không chỉ sửa.** Markdown, LaTeX, PDF, Word, PowerPoint, bảng tính, CSV, sổ Jupyter, EPUB… mở ra thành trang đọc. Bấm một cái để về mã nguồn, hoặc xem cả hai cạnh nhau.
- **Xem trang web trong tab.** Bấm link trong tài liệu hoặc trong câu trả lời của Claude là trang mở ngay trong cửa sổ, tiện khi chạy thử ở `localhost`. Trên macOS bật sẵn; trên Windows còn mới, bật trong Cài đặt; trên Linux link mở ở trình duyệt của bạn.
- **Claude Code, mỗi dự án một tài khoản.** Nhiều phiên theo tab, `/fork` và `/branch` để chép hội thoại sang tab riêng, xin quyền, duyệt kế hoạch, lịch sử phiên, nhắc phần tiếp theo khi gõ prompt (tuỳ chọn), sơ đồ các agent mà Claude tạo ra. Esu IDE chạy bản Claude Code bạn đã cài, không đọc hay lưu token.
- **Trình duyệt cho Claude dùng.** Nhờ Claude chạy thử web của bạn: nó mở một tab cạnh mã nguồn, bấm, gõ, thử bề ngang điện thoại và đọc lỗi console. Trang ngoài máy bạn thì phải được bạn cho phép. Mỗi phiên Claude có tab riêng, mỗi dự án có đăng nhập riêng. Trang MCP giúp thêm và đăng nhập các công cụ khác. Trình duyệt này có trên macOS và Windows.
- **Simulator iOS và Android trong tab.** Chạy app ngay cạnh mã nguồn. Claude cũng thao tác được: nhờ nó đi qua các luồng chính, nó báo lại chỗ nào chạy, chỗ nào hỏng. Thiếu phần nào thì tải ngay trong tab, dùng xong thì dọn được. iOS cần macOS và Xcode.
- **Git.** Stage theo file hoặc theo đoạn, commit, diff, nhánh, sơ đồ commit, và thư mục chứa nhiều kho. Mỗi dự án một tài khoản GitHub, qua GitHub CLI.
- **Terminal, task và debug** qua Debug Adapter Protocol.
- **Kiểm tra bảo mật.** Lỗ hổng đã biết trong thư viện (đối chiếu ngay trên máy), quét mã theo OWASP Top 10 bằng Semgrep, tìm khoá bị lộ bằng Gitleaks, tìm mã độc trong dự án, commit, nhánh hoặc pull request bằng YARA-X.
- **Extension** chạy bằng WebAssembly trong sandbox và phải xin từng quyền. Không dùng được extension của VS Code.
- **Giao diện tiếng Việt và tiếng Anh.** Thêm ngôn ngữ khác bằng extension.

## Cài đặt

Tải gói ở [trang phát hành](https://github.com/ezcon-dev/ezcon-ide/releases). Nếu ở đó chưa có gì, hãy build từ mã nguồn.

| Hệ điều hành | File |
|---|---|
| macOS 12 trở lên, chip Apple và Intel | `Esu-IDE-<phiên bản>-macos.dmg` |
| Windows 10 (1809) trở lên, x64 | `Esu-IDE-<phiên bản>-windows-x64-setup.exe`, hoặc bản `.zip` |
| Debian, Ubuntu 22.04 trở lên, x64 và ARM64 | `.deb` |
| Linux khác có glibc 2.35 trở lên | `.tar.xz`, giải nén rồi chạy `esu` |

Bản macOS được ký và Apple công chứng. Bộ cài Windows chưa ký bằng chứng chỉ của Microsoft nên SmartScreen có thể cảnh báo. Đối chiếu file tải về bằng `SHA256SUMS` trên trang phát hành.

Máy Mac dùng chip Intel không quét OWASP được, vì Semgrep không có bản cho chip này.

Không bắt buộc: [Claude Code](https://claude.com/claude-code) để dùng khung Claude, và language server cho ngôn ngữ bạn dùng.

## Build từ mã nguồn

Cần [Rust](https://rustup.rs) bản stable mới và Git.

```sh
git clone https://github.com/ezcon-dev/ezcon-ide.git
cd ezcon-ide
cargo run --release -p esu-app
```

- **macOS:** cài Xcode Command Line Tools (`xcode-select --install`).
- **Linux:** cài các gói ghi trong [release.yml](.github/workflows/release.yml), phần `linux`.
- **Windows:** cài Visual Studio Build Tools kèm Windows SDK, và thêm thư mục chứa `fxc.exe` vào `PATH`.

Build kiểu này không kèm các bộ quét. Muốn có gói đầy đủ, dùng `scripts/bundle.sh` (app macOS), `scripts/release-linux.sh` hoặc `scripts/release-windows.sh`.

## App kết nối tới đâu

Không thu thập số liệu, không cần tài khoản Esu IDE. App kết nối tới:

| Dịch vụ | Khi nào | Cách tắt |
|---|---|---|
| Trang phát hành của dự án này trên GitHub | Lúc mở app và mỗi 6 giờ, để hỏi bản mới. Chỉ bản đóng gói | Cài đặt |
| OSV, CVE List, CISA KEV, FIRST EPSS | Vài giờ một lần, để tải dữ liệu lỗ hổng. Không gửi tên thư viện của bạn | Cài đặt |
| semgrep.dev | Lần đầu quét OWASP, để tải bộ luật | Không chạy quét |
| GitHub (DataDog/guarddog) | Khi tìm mã độc, mỗi ngày tối đa một lần, để tải bộ luật | Không chạy quét |
| Remote Git của dự án | Khi quét pull request, để tải nó về | Không quét pull request |
| Marketplace extension | Chỉ những nơi bạn tự thêm | Bỏ marketplace |
| dl.google.com | Khi mở tab Simulator mà máy chưa có emulator Android, để hiện dung lượng và giấy phép; chỉ tải khi bạn đồng ý | Không mở tab |
| Apple, qua Xcode | Khi bạn bấm nút tải simulator iOS | Không bấm |
| Trang web | Chỉ những trang bạn mở, hoặc bạn cho Claude mở. Tab còn mở sẽ tải lại khi bạn quay lại tab đó. Trang không mở được file trên máy, không dùng được camera, không tải file về | Cài đặt, để mở link bằng trình duyệt |

Claude Code, language server, Git, GitHub CLI, MCP server và extension tự mở kết nối của chúng.

## Đóng góp

Báo lỗi, bản dịch và mã nguồn đều được hoan nghênh, bằng tiếng Việt hoặc tiếng Anh. Xem [CONTRIBUTING.md](CONTRIBUTING.md). Lỗ hổng bảo mật xin báo [kín](SECURITY.md), đừng mở issue.

Tài liệu: [viết extension](docs/EXTENSIONS.md), [API marketplace](docs/MARKETPLACE-API.md), [ghi chú thiết kế](docs/ESU-IDE-PLAN.md).

## Giấy phép

[Apache License 2.0](LICENSE). Gói phát hành còn chứa Semgrep, Gitleaks, YARA-X và các phần khác theo [giấy phép riêng](third-party/NOTICE.md).

Esu IDE là dự án độc lập, không do Anthropic, Semgrep, Gitleaks, Microsoft, Apple hay Google làm ra hoặc bảo trợ. Claude là nhãn hiệu của Anthropic.
