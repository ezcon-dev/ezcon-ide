#!/bin/sh
# Tạo khoá ký bản cập nhật cho Windows và Linux (macOS dùng chữ ký của Apple). Chạy một lần, trên máy phát hành:
#   sh scripts/update-key.sh
# Khoá riêng nằm ở ~/keystores/esu-update.key (đổi bằng UPDATE_KEY_FILE), không gửi đi đâu và không in ra.
# Khoá công khai ghi vào assets/update.pub, phải commit thì bản dựng sau mới dùng được.
# Hãy sao lưu khoá riêng: mất nó thì các bản đã cài không tự cập nhật được nữa, phải tải lại bằng tay.
set -eu
cd "$(dirname "$0")/.."
key=${UPDATE_KEY_FILE:-$HOME/keystores/esu-update.key}
have=$(tr -d '[:space:]' < assets/update.pub)
[ -z "$have" ] || [ -s "$key" ] || { echo "Đã có khoá công khai nhưng không thấy $key. Lấy lại khoá từ bản sao lưu, đừng tạo khoá mới." >&2; exit 1; }
cargo build --quiet --locked -p esu-app
mkdir -p "$(dirname "$key")"
[ -s "$key" ] || target/debug/esu key new "$key" > /dev/null
target/debug/esu key public "$key" > assets/update.pub
echo "Khoá riêng: $key. Hãy sao lưu nó, rồi commit assets/update.pub."
