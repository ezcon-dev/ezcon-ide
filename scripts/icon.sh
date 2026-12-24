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
# Windows: file .ico chỉ là các ảnh PNG xếp sau một bảng chỉ mục.
for s in 24 48 64; do sips -z $s $s "$tmp/full.png" --out "$set/ico_$s.png" >/dev/null; done
python3 - "$set" assets/AppIcon.ico <<'P'
import struct, sys
d, out = sys.argv[1:]
f = {16: "icon_16x16", 24: "ico_24", 32: "icon_32x32", 48: "ico_48", 64: "ico_64", 128: "icon_128x128", 256: "icon_256x256"}
imgs = [(s, open(f"{d}/{n}.png", "rb").read()) for s, n in f.items()]
at, head = 6 + 16 * len(imgs), struct.pack("<HHH", 0, 1, len(imgs))
for s, b in imgs:
    head += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(b), at); at += len(b)
open(out, "wb").write(head + b"".join(b for _, b in imgs))
P
