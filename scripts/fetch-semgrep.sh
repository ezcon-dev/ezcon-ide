#!/bin/sh
# Lấy phần lõi Semgrep (không cần Python) từ gói chính thức trên PyPI vào target/semgrep.
# Dùng: fetch-semgrep.sh [macos|linux|windows] [arm64|x64]; bỏ trống là máy này.
# Đổi phiên bản: sửa version, đường dẫn và mã băm theo https://pypi.org/pypi/semgrep/json
set -eu
version=1.190.0
case "$(uname -s)" in Darwin) os=macos;; Linux) os=linux;; *) os=windows;; esac
case "$(uname -m)" in arm64|aarch64) arch=arm64;; *) arch=x64;; esac
os=${1:-$os} arch=${2:-$arch}
case "$os-$arch" in
  macos-arm64) tag=macosx_11_0_arm64 dir=cc/77/be85c2d82c1a2641c04c3fc8416790e30859eb8f1d454de755119cd38b51 sha=ca7376c3494760108044fed59025a2ea96259fb4de16d0fd1f585d4a61bc6999;;
  linux-arm64) tag=manylinux_2_34_aarch64 dir=ff/3f/aa8a96b3e3b8f92fea02c4539eb684f8860359fc17b1799006f2a121741e sha=ac42234b282d395bee8799512b1ef96c1b7b336a10875b915bae41aad9e36a08;;
  linux-x64) tag=manylinux_2_34_x86_64 dir=3f/42/7f8434f18c4a915ef59b444d074ad8a57cbec65d45df284f21654f94789d sha=6a93bd55b979c9bbb9297bc30d6df287e38ddb77fc4102ea03247075d751cadb;;
  windows-x64) tag=win_amd64 dir=40/f5/b996f31eb4e46eecb3e08e5ca257415d1464555a166fd57a00bfaf85e38b sha=bf6f2f39523476944e15e40942123b0f172e404ef0e2f9bb28a16adf0c3ff762;;
  *) echo "Semgrep không phát hành bản $os $arch, bỏ qua" >&2; exit 0;;
esac
cd "$(dirname "$0")/.."
out=target/semgrep
[ "$(cat $out/version 2>/dev/null || true)" = "$version-$os-$arch" ] && exit 0
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
whl="${SEMGREP_WHL:-$tmp/s.whl}"
[ -f "$whl" ] || curl -fsSL --retry 3 --proto '=https' -o "$whl" "https://files.pythonhosted.org/packages/$dir/semgrep-$version-cp310.cp311.cp312.cp313.cp314.cp315.py310.py311.py312.py313.py314.py315-none-$tag.whl"
got=$(if command -v sha256sum >/dev/null; then sha256sum "$whl"; else shasum -a 256 "$whl"; fi | cut -d' ' -f1)
[ "$got" = "$sha" ] || { echo "Gói Semgrep sai mã băm" >&2; exit 1; }
unzip -q "$whl" 'semgrep-*/purelib/semgrep/bin/*' -d "$tmp/x"
rm -rf $out; mkdir -p $out
bin=$(echo "$tmp"/x/semgrep-*.data/purelib/semgrep/bin)
# Tên osemgrep bật chế độ dòng lệnh đầy đủ của phần lõi.
if [ "$os" = windows ]; then
  mv "$bin/semgrep-core.exe" $out/osemgrep.exe; mv "$bin"/*.dll $out/
else
  mv "$bin/semgrep-core" $out/osemgrep; mv "$bin/libs" $out/libs; chmod +x $out/osemgrep
fi
# Gói cho Linux không kèm giấy phép, nên dùng bản lưu sẵn trong kho (lấy từ gói chính thức).
cp third-party/semgrep-LICENSE $out/LICENSE
echo "$version-$os-$arch" > $out/version
