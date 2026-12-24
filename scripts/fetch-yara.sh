#!/bin/sh
# Lấy YARA-X (`yr`) từ bản phát hành chính thức trên GitHub vào target/yara-x.
# Dùng: fetch-yara.sh [macos|linux|windows] [arm64|x64|universal]; bỏ trống là máy này.
# Đổi phiên bản: sửa version và các mã băm theo mục digest của từng file trên trang phát hành.
set -eu
version=1.25.0
case "$(uname -s)" in Darwin) os=macos;; Linux) os=linux;; *) os=windows;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64;; *) arch=x64;; esac
os=${1:-$os} arch=${2:-$arch}
cd "$(dirname "$0")/.."
out=target/yara-x
[ "$(cat $out/version 2>/dev/null || true)" = "$version-$os-$arch" ] && exit 0
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
get() { # hệ, máy, thư mục nhận
  ext=tar.gz
  case "$1-$2" in
    macos-arm64) sha=67d44ab94d746a1f493315764a60b1c17f5aeb2bd0bc2ad7848545a572a3f099 n=aarch64-apple-darwin;;
    macos-x64) sha=a18674b2412a332a86fd3821a63a99f067d84ecb73d39a4d7965d9b6d86d8b08 n=x86_64-apple-darwin;;
    linux-arm64) sha=06d73202cfccaa842c883083988812fe1e484241f563f41a2c0bfcd2d33a51c4 n=aarch64-unknown-linux-gnu;;
    linux-x64) sha=d41f47bf8f22fd68c70ca4d72c1d26276a81b247b23afb48acc19944ac2a3cd8 n=x86_64-unknown-linux-gnu;;
    windows-x64) sha=9798c3bcb81652df005f00b9b72e92732c998e925a2973dbd2558ad6f5ccc0ea n=x86_64-pc-windows-msvc ext=zip;;
    *) echo "YARA-X không có bản $1 $2" >&2; exit 1;;
  esac
  mkdir -p "$3"
  curl -fsSL --retry 3 --proto '=https' -o "$3/y.$ext" "https://github.com/VirusTotal/yara-x/releases/download/v$version/yara-x-v$version-$n.$ext"
  [ "$(sum "$3/y.$ext")" = "$sha" ] || { echo "Gói YARA-X sai mã băm" >&2; exit 1; }
  if [ $ext = zip ]; then sh scripts/unzip.sh "$3/y.zip" "$3"; else tar xzf "$3/y.tar.gz" -C "$3" yr; fi
}
rm -rf $out; mkdir -p $out
if [ "$arch" = universal ]; then
  get macos arm64 "$tmp/a"; get macos x64 "$tmp/b"
  lipo -create "$tmp/a/yr" "$tmp/b/yr" -output $out/yr
else
  get "$os" "$arch" "$tmp/a"
  cp "$tmp"/a/yr* $out/
fi
# Gói phát hành không kèm giấy phép, nên dùng bản lưu sẵn trong kho.
cp third-party/yara-x-LICENSE $out/LICENSE
echo "$version-$os-$arch" > $out/version
