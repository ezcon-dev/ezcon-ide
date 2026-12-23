#!/bin/sh
# Dựng assets/AppIcon.icns từ assets/icon.svg bằng công cụ có sẵn của macOS. Chỉ chạy khi sửa hình.
set -eu
cd "$(dirname "$0")/.."
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
set="$tmp/AppIcon.iconset"; mkdir "$set"
sips -s format png assets/icon.svg --out "$tmp/full.png" >/dev/null
for s in 16 32 128 256 512; do
  sips -z $s $s "$tmp/full.png" --out "$set/icon_${s}x${s}.png" >/dev/null
  d=$((s * 2)); sips -z $d $d "$tmp/full.png" --out "$set/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$set" -o assets/AppIcon.icns
