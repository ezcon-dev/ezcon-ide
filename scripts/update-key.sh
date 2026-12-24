#!/bin/sh
# Tạo khoá ký bản cập nhật cho Windows và Linux (macOS dùng chữ ký của Apple). Chỉ chạy một lần:
#   sh scripts/update-key.sh [chủ/kho]
# Khoá riêng nằm ở ~/keystores/esu-update.key và trong environment "release" của kho GitHub, không in ra.
# Khoá công khai ghi vào assets/update.pub, phải commit thì bản dựng sau mới dùng được.
# Giữ kỹ khoá riêng: mất nó thì các bản đã cài không tự cập nhật được nữa, phải tải lại bằng tay.
set -eu
cd "$(dirname "$0")/.."
repo=${1:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}
key=${UPDATE_KEY_FILE:-$HOME/keystores/esu-update.key}
printf 'Tạo khoá cập nhật và nạp lên kho %s. Ai giữ khoá này phát hành được bản cập nhật cho mọi máy Windows, Linux. Tiếp tục? [y/N] ' "$repo"
read -r a; [ "$a" = y ] || exit 1
cargo build --quiet --locked -p esu-app
mkdir -p "$(dirname "$key")"
[ -s "$key" ] || target/debug/esu key new "$key" > /dev/null
target/debug/esu key public "$key" > assets/update.pub
tr -d '\r\n' < "$key" | gh secret set UPDATE_KEY --repo "$repo" --env release
echo "Xong. Giờ commit assets/update.pub rồi phát hành bản mới."
