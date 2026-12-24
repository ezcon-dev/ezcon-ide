#!/bin/sh
# Bản phát hành cho Windows x64: bộ cài .exe và .zip vào dist/. Chạy trong Git Bash trên Windows.
# Phải build trên Windows: shader Direct3D chỉ biên dịch được bằng fxc.exe của Windows SDK.
# Bộ cài cần Inno Setup 6 (winget install JRSoftware.InnoSetup); không có thì chỉ ra .zip.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
export ESU_BUILD="${ESU_BUILD:-$(git rev-parse --short HEAD), $(date +%Y-%m-%d)}"
# Gắn sẵn thư viện C của Microsoft, máy người dùng không phải cài Visual C++ Redistributable.
export RUSTFLAGS="-C target-feature=+crt-static"
t=x86_64-pc-windows-msvc
cargo build --locked --release -p esu-app --target $t
cargo build --locked --release --manifest-path engines/esu-sec/Cargo.toml --target-dir target/esu-sec --target $t
sh scripts/fetch-semgrep.sh windows x64
sh scripts/fetch-gitleaks.sh windows x64
sh scripts/fetch-yara.sh windows x64
name="Esu-IDE-$version-windows-x64" dir=target/windows
rm -rf "$dir"; mkdir -p "$dir/$name/resources" dist
cp target/$t/release/esu.exe target/esu-sec/$t/release/esu-sec.exe "$dir/$name/"
cp -R target/semgrep target/gitleaks target/yara-x LICENSE NOTICE third-party/NOTICE.md "$dir/$name/resources/"
python scripts/licenses.py "$dir/$name/resources/THIRD-PARTY-LICENSES.txt"
cp scripts/gitleaks.toml "$dir/$name/resources/gitleaks/"
rm -f "dist/$name.zip"
powershell -NoProfile -Command "Compress-Archive -Path '$dir/$name' -DestinationPath 'dist/$name.zip'"
iscc="${ISCC:-/c/Program Files (x86)/Inno Setup 6/ISCC.exe}"
if [ -f "$iscc" ]; then
  MSYS2_ARG_CONV_EXCL='*' "$iscc" /Qp "/DVersion=$version" "/DSource=..\\target\\windows\\$name" "/DOut=..\\dist" 'scripts\windows.iss'
else
  echo "Không thấy Inno Setup, chỉ có bản .zip" >&2
fi
ls -lh dist/*windows*
