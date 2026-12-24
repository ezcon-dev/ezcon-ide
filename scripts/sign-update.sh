#!/bin/sh
# Ký SHA256SUMS để app kiểm trước khi tự cập nhật: sign-update.sh <file>, tạo <file>.sig.
# Khoá lấy từ biến UPDATE_KEY (32 byte, mã base64), do scripts/update-key.sh tạo. Cần OpenSSL 3.
set -eu
key=$(cd "$(dirname "$0")/.." && tr -d '[:space:]' < assets/update.pub)
if [ -z "${UPDATE_KEY:-}" ]; then
  [ -z "$key" ] || { echo "Thiếu UPDATE_KEY: app đang chờ bản phát hành có chữ ký" >&2; exit 1; }
  echo "Chưa có khoá cập nhật: Windows và Linux chỉ báo bản mới, không tự cài. Xem scripts/update-key.sh" >&2; exit 0
fi
umask 077
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
# 16 byte đầu là phần mở đầu cố định của khoá riêng Ed25519 dạng PKCS#8.
{ printf '\060\056\002\001\000\060\005\006\003\053\145\160\004\042\004\040'; printf %s "$UPDATE_KEY" | openssl base64 -d -A; } > "$tmp/key.der"
have=$(openssl pkey -inform DER -in "$tmp/key.der" -pubout -outform DER | tail -c 32 | openssl base64 -A)
[ "$have" = "$key" ] || { echo "UPDATE_KEY không ứng với assets/update.pub" >&2; exit 1; }
# Cùng câu với esu_ext::sign: tên miền, rồi checksum của file.
printf 'esu-update-v1\n%s\n' "$(openssl dgst -sha256 -r "$1" | cut -c1-64)" > "$tmp/message"
openssl pkeyutl -sign -rawin -keyform DER -inkey "$tmp/key.der" -in "$tmp/message" | openssl base64 -A > "$1.sig"
echo "Đã ký $1"
