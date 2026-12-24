# Phần mềm đi kèm Esu IDE

Esu IDE gọi Semgrep và Gitleaks như chương trình riêng, không sửa đổi.
Giấy phép đầy đủ nằm ở file `LICENSE` trong thư mục `semgrep` và `gitleaks`.

| Phần | Giấy phép | Mã nguồn |
|---|---|---|
| Semgrep 1.190.0 (`osemgrep`) | LGPL-2.1-or-later | https://github.com/semgrep/semgrep/tree/v1.190.0 |
| Gitleaks 8.30.1 | MIT | https://github.com/gitleaks/gitleaks/tree/v8.30.1 |
| GMP | LGPL-3.0-or-later hoặc GPL-2.0-or-later | https://gmplib.org |
| libdwarf | LGPL-2.1 | https://github.com/davea42/libdwarf-code |
| tree-sitter | MIT | https://github.com/tree-sitter/tree-sitter |
| Các bộ ngữ pháp `tree-sitter-*` (nằm trong app, để tô màu và nhắc lệnh) | MIT | https://crates.io/search?q=tree-sitter |
| PCRE2 | BSD-3-Clause | https://github.com/PCRE2Project/pcre2 |
| Zstandard | BSD-3-Clause | https://github.com/facebook/zstd |
| libev | BSD-2-Clause | http://software.schmorp.de/pkg/libev.html |

Bộ luật OWASP Top 10 của Semgrep không đi kèm. IDE tải nó từ semgrep.dev khi quét lần đầu;
việc dùng bộ luật theo Semgrep Rules License v1.0 (chỉ cho mục đích nội bộ của người dùng).
