#!/bin/sh
# Lấy Gitleaks từ bản phát hành chính thức trên GitHub vào target/gitleaks.
# Dùng: fetch-gitleaks.sh [macos|linux|windows] [arm64|x64|universal]; bỏ trống là máy này.
# Đổi phiên bản: sửa version và các mã băm theo file gitleaks_<bản>_checksums.txt
set -eu
version=8.30.1
case "$(uname -s)" in Darwin) os=macos;; Linux) os=linux;; *) os=windows;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64;; *) arch=x64;; esac
os=${1:-$os} arch=${2:-$arch}
cd "$(dirname "$0")/.."
out=target/gitleaks
[ "$(cat $out/version 2>/dev/null || true)" = "$version-$os-$arch" ] && exit 0
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
sum() { if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1; }
get() { # hệ, máy, thư mục nhận
  ext=tar.gz
  case "$1-$2" in
    macos-arm64) sha=b40ab0ae55c505963e365f271a8d3846efbc170aa17f2607f13df610a9aeb6a5 n=darwin_arm64;;
    macos-x64) sha=dfe101a4db2255fc85120ac7f3d25e4342c3c20cf749f2c20a18081af1952709 n=darwin_x64;;
    linux-arm64) sha=e4a487ee7ccd7d3a7f7ec08657610aa3606637dab924210b3aee62570fb4b080 n=linux_arm64;;
    linux-x64) sha=551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb n=linux_x64;;
    windows-x64) sha=d29144deff3a68aa93ced33dddf84b7fdc26070add4aa0f4513094c8332afc4e n=windows_x64 ext=zip;;
    *) echo "Gitleaks không có bản $1 $2" >&2; exit 1;;
  esac
  mkdir -p "$3"
  curl -fsSL --retry 3 --proto '=https' -o "$3/g.$ext" "https://github.com/gitleaks/gitleaks/releases/download/v$version/gitleaks_${version}_$n.$ext"
  [ "$(sum "$3/g.$ext")" = "$sha" ] || { echo "Gói Gitleaks sai mã băm" >&2; exit 1; }
  if [ $ext = zip ]; then sh scripts/unzip.sh "$3/g.zip" "$3"; else tar xzf "$3/g.tar.gz" -C "$3" gitleaks LICENSE; fi
}
rm -rf $out; mkdir -p $out
if [ "$arch" = universal ]; then
  get macos arm64 "$tmp/a"; get macos x64 "$tmp/b"
  lipo -create "$tmp/a/gitleaks" "$tmp/b/gitleaks" -output $out/gitleaks
  cp "$tmp/a/LICENSE" $out/
else
  get "$os" "$arch" "$tmp/a"
  cp "$tmp"/a/gitleaks* "$tmp/a/LICENSE" $out/
fi
echo "$version-$os-$arch" > $out/version
