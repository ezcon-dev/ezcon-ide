#!/bin/sh
# Đối số thêm (vd. --json) đi thẳng tới Semgrep; thông báo ra stderr để không lẫn vào kết quả.
# Quét mã nguồn trong thư mục hiện tại theo OWASP Top 10, bằng Semgrep đi kèm IDE.
# Giấy phép của bộ luật không cho phân phối lại, nên tải thẳng từ semgrep.dev và giữ trên máy.
set -u
here=$(cd "$(dirname "$0")" && pwd)
dir="${ESU_STATE_DIR:-$HOME/Library/Application Support/Esu IDE}/semgrep"
rules="$dir/owasp-top-ten.yml"
mkdir -p "$dir"
if [ -z "$(find "$rules" -mtime -7 2>/dev/null)" ]; then
  echo "Đang tải bộ luật OWASP Top 10 từ semgrep.dev…" >&2
  if curl -fsSL --proto '=https' -m 60 -o "$rules.$$" https://semgrep.dev/c/p/owasp-top-ten && head -1 "$rules.$$" | grep -q '^rules:'; then
    mv "$rules.$$" "$rules"
  else
    rm -f "$rules.$$"
    [ -f "$rules" ] || { echo "Không tải được bộ luật. Hãy kiểm tra mạng rồi quét lại." >&2; exit 1; }
    echo "Không tải được bản mới, dùng bộ luật đã lưu." >&2
  fi
fi
SEMGREP_SETTINGS_FILE="$dir/settings.yml" "$here/semgrep/osemgrep" scan --experimental --config "$rules" --metrics off --disable-version-check "$@" .
code=$?
[ $code -eq 0 ] || echo "Semgrep dừng với mã $code, kết quả có thể thiếu." >&2
exit $code
