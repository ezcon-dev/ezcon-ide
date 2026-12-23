#!/bin/sh
# Lấy Gitleaks từ bản phát hành chính thức trên GitHub vào target/gitleaks.
# Đổi phiên bản: sửa version và hai mã băm theo file gitleaks_<bản>_checksums.txt
set -eu
version=8.30.1
case "$(uname -m)" in
  arm64) arch=arm64 sha=b40ab0ae55c505963e365f271a8d3846efbc170aa17f2607f13df610a9aeb6a5;;
  *) arch=x64 sha=dfe101a4db2255fc85120ac7f3d25e4342c3c20cf749f2c20a18081af1952709;;
esac
cd "$(dirname "$0")/.."
out=target/gitleaks
[ "$(cat $out/version 2>/dev/null || true)" = "$version-$arch" ] && exit 0
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
curl -fL --proto '=https' -o "$tmp/g.tgz" "https://github.com/gitleaks/gitleaks/releases/download/v$version/gitleaks_${version}_darwin_$arch.tar.gz"
echo "$sha  $tmp/g.tgz" | shasum -a 256 -c - >/dev/null || { echo "Gói Gitleaks sai mã băm" >&2; exit 1; }
rm -rf $out; mkdir -p $out
tar xzf "$tmp/g.tgz" -C $out gitleaks LICENSE
echo "$version-$arch" > $out/version
