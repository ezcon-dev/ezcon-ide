# Phần mềm đi kèm Esu IDE

Esu IDE gọi Semgrep, Gitleaks và YARA-X như chương trình riêng, không sửa đổi.
Giấy phép đầy đủ nằm ở file `LICENSE` trong thư mục `semgrep`, `gitleaks` và `yara-x`.

| Phần | Giấy phép | Mã nguồn |
|---|---|---|
| Semgrep 1.190.0 (`osemgrep`) | LGPL-2.1-or-later | https://github.com/semgrep/semgrep/tree/v1.190.0 |
| Gitleaks 8.30.1 | MIT | https://github.com/gitleaks/gitleaks/tree/v8.30.1 |
| YARA-X 1.25.0 (`yr`) | BSD-3-Clause | https://github.com/VirusTotal/yara-x/tree/v1.25.0 |
| GMP | LGPL-3.0-or-later hoặc GPL-2.0-or-later | https://gmplib.org |
| libdwarf | LGPL-2.1 | https://github.com/davea42/libdwarf-code |
| tree-sitter | MIT | https://github.com/tree-sitter/tree-sitter |
| Các bộ ngữ pháp `tree-sitter-*` (nằm trong app, để tô màu và nhắc lệnh) | MIT | https://crates.io/search?q=tree-sitter |
| PCRE2 | BSD-3-Clause | https://github.com/PCRE2Project/pcre2 |
| Zstandard | BSD-3-Clause | https://github.com/facebook/zstd |
| libev | BSD-2-Clause | http://software.schmorp.de/pkg/libev.html |

Bộ luật OWASP Top 10 của Semgrep không đi kèm. IDE tải nó từ semgrep.dev khi quét lần đầu;
việc dùng bộ luật theo Semgrep Rules License v1.0 (chỉ cho mục đích nội bộ của người dùng).

Bộ luật tìm mã độc của GuardDog (Datadog, Apache-2.0, https://github.com/DataDog/guarddog) cũng không đi kèm.
IDE tải nó từ GitHub khi quét mã độc, mỗi ngày tối đa một lần.
