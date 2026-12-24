#!/bin/sh
# Bung file zip: unzip.sh <file> <thư mục>. Git Bash trên Windows có thể không có unzip nên dùng Python thay.
set -eu
if command -v unzip >/dev/null; then exec unzip -q "$1" -d "$2"; fi
for p in python3 python; do
  # Trên Windows, python3 có khi chỉ là lối tắt mở Microsoft Store, không chạy được.
  if "$p" -c '' 2>/dev/null; then exec "$p" -m zipfile -e "$1" "$2"; fi
done
echo "Cần unzip hoặc Python để bung $1" >&2; exit 1
