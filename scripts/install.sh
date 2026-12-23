#!/bin/sh
# Đưa "target/Esu IDE.app" vào /Applications. Không thay khi app đang chạy: macOS sẽ không
# xác minh được chữ ký của tiến trình đó nữa, nên hộp chọn file/thư mục không mở được.
set -eu
cd "$(dirname "$0")/.."
new="target/Esu IDE.app" app="/Applications/Esu IDE.app" tmp="/Applications/.Esu IDE new.app" old="/Applications/.Esu IDE old.app"
running() { ps -axo comm= | grep -qxF "$app/Contents/MacOS/esu"; }
codesign --verify --deep --strict "$new"
test -s "$new/Contents/Info.plist"
if running; then echo "Esu IDE đang chạy. Thoát (Cmd+Q) rồi chạy lại lệnh này." >&2; exit 1; fi
rm -rf "$tmp" "$old"
ditto "$new" "$tmp"
codesign --verify --deep --strict "$tmp"
if running; then rm -rf "$tmp"; echo "Esu IDE vừa được mở. Thoát (Cmd+Q) rồi chạy lại lệnh này." >&2; exit 1; fi
[ ! -e "$app" ] || mv "$app" "$old"
mv "$tmp" "$app"
rm -rf "$old"
echo "Đã cài $app"
