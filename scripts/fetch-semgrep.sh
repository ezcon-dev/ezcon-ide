#!/bin/sh
# Lấy phần lõi Semgrep (không cần Python) từ gói chính thức trên PyPI vào target/semgrep.
# Đổi phiên bản: sửa cả ba dòng dưới theo https://pypi.org/pypi/semgrep/json
set -eu
version=1.190.0
sha=ca7376c3494760108044fed59025a2ea96259fb4de16d0fd1f585d4a61bc6999
url="https://files.pythonhosted.org/packages/cc/77/be85c2d82c1a2641c04c3fc8416790e30859eb8f1d454de755119cd38b51/semgrep-$version-cp310.cp311.cp312.cp313.cp314.cp315.py310.py311.py312.py313.py314.py315-none-macosx_11_0_arm64.whl"
cd "$(dirname "$0")/.."
out=target/semgrep
[ "$(uname -m)" = arm64 ] || { echo "Semgrep không phát hành bản macOS cho máy Intel, bỏ qua" >&2; exit 0; }
[ "$(cat $out/version 2>/dev/null || true)" = "$version" ] && exit 0
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
whl="${SEMGREP_WHL:-$tmp/s.whl}"
[ -f "$whl" ] || curl -fL --proto '=https' -o "$whl" "$url"
echo "$sha  $whl" | shasum -a 256 -c - >/dev/null || { echo "Gói Semgrep sai mã băm" >&2; exit 1; }
unzip -q "$whl" 'semgrep-*/purelib/semgrep/bin/semgrep-core' 'semgrep-*/purelib/semgrep/bin/libs/*' '*/licenses/LICENSE' -d "$tmp/x"
rm -rf $out; mkdir -p $out
# Tên osemgrep bật chế độ dòng lệnh đầy đủ của phần lõi.
mv "$tmp"/x/semgrep-*.data/purelib/semgrep/bin/semgrep-core $out/osemgrep
mv "$tmp"/x/semgrep-*.data/purelib/semgrep/bin/libs $out/libs
mv "$tmp"/x/semgrep-*.dist-info/licenses/LICENSE $out/LICENSE
chmod +x $out/osemgrep
echo $version > $out/version
