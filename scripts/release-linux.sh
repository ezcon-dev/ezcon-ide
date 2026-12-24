#!/bin/sh
# Bản phát hành cho Linux: .deb và .tar.xz vào dist/. Dùng: release-linux.sh [arm64|x64]; bỏ trống là máy này.
# Build cho loại chip khác cần trình liên kết chéo, đặt qua CARGO_TARGET_<máy>_LINKER.
# Nên chạy trên Ubuntu 22.04: bản dựng dùng được từ glibc 2.35 trở lên. Gói cần cài: xem .github/workflows/release.yml
set -eu
cd "$(dirname "$0")/.."
out=${CARGO_TARGET_DIR:-target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
case "${1:-$(uname -m)}" in
  aarch64|arm64) arch=arm64 deb=arm64 t=aarch64-unknown-linux-gnu;;
  x86_64|x64) arch=x64 deb=amd64 t=x86_64-unknown-linux-gnu;;
  *) echo "Chưa hỗ trợ ${1:-$(uname -m)}" >&2; exit 1;;
esac
export ESU_BUILD="${ESU_BUILD:-$(git rev-parse --short HEAD), $(date +%Y-%m-%d)}" CARGO_PROFILE_RELEASE_STRIP=true
cargo build --locked --release -p esu-app --target $t
cargo build --locked --release --manifest-path engines/esu-sec/Cargo.toml --target-dir "$out/esu-sec" --target $t
sh scripts/fetch-semgrep.sh linux $arch
sh scripts/fetch-gitleaks.sh linux $arch
sh scripts/fetch-yara.sh linux $arch
tmp=$(mktemp -d); trap 'rm -rf "$tmp"' EXIT
app="$tmp/deb/opt/esu-ide"
mkdir -p "$app/resources" "$tmp/deb/usr/bin" "$tmp/deb/usr/share/applications" "$tmp/deb/usr/share/icons/hicolor/scalable/apps" "$tmp/deb/DEBIAN" dist
cp "$out/$t/release/esu" "$out/esu-sec/$t/release/esu-sec" "$app/"
cp -R target/semgrep target/gitleaks target/yara-x LICENSE NOTICE third-party/NOTICE.md "$app/resources/"
python3 scripts/licenses.py "$app/resources/THIRD-PARTY-LICENSES.txt"
mkdir -p "$tmp/deb/usr/share/doc/esu-ide"; cat NOTICE LICENSE > "$tmp/deb/usr/share/doc/esu-ide/copyright"
cp scripts/gitleaks.toml "$app/resources/gitleaks/"
cp assets/icon.svg "$tmp/deb/usr/share/icons/hicolor/scalable/apps/esu-ide.svg"
cp assets/esu-ide.desktop "$tmp/deb/usr/share/applications/"
ln -s /opt/esu-ide/esu "$tmp/deb/usr/bin/esu"
cat > "$tmp/deb/DEBIAN/control" <<C
Package: esu-ide
Version: $version
Architecture: $deb
Maintainer: Esu IDE <esu-ide@localhost>
Section: devel
Homepage: https://github.com/ezcon-dev/ezcon-ide
Priority: optional
Installed-Size: $(du -sk "$tmp/deb" | cut -f1)
Depends: libc6 (>= 2.35), libstdc++6, libxkbcommon0, libxkbcommon-x11-0, libxcb1, libfontconfig1, libfreetype6, libwayland-client0, libvulkan1, git, curl, ca-certificates
Recommends: mesa-vulkan-drivers, xdg-desktop-portal
Description: Code editor for many projects and many Claude accounts
C
dpkg-deb --root-owner-group -Zxz -b "$tmp/deb" "dist/Esu-IDE-$version-linux-$arch.deb" >/dev/null
# Bản giải nén rồi chạy, cho các hệ không dùng .deb.
name="Esu-IDE-$version-linux-$arch"
mkdir "$tmp/$name"; cp -R "$app/." "$tmp/$name/"; cp assets/icon.svg "$tmp/$name/esu-ide.svg"
tar -C "$tmp" --owner=0 --group=0 -cJf "dist/$name.tar.xz" "$name"
ls -lh dist/*linux*
