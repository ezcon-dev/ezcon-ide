#!/bin/sh
# Đóng gói "target/Esu IDE.app" kèm engine CVE. Không cài đi đâu, không cần quyền quản trị.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p esu-app
cargo build --release --manifest-path engines/esu-sec/Cargo.toml --target-dir target/esu-sec
sh scripts/fetch-semgrep.sh
sh scripts/fetch-gitleaks.sh
app="target/Esu IDE.app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' crates/esu-app/Cargo.toml Cargo.toml | head -1)
rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp target/release/esu target/esu-sec/release/esu-sec "$app/Contents/MacOS/"
strip -x "$app/Contents/MacOS/esu" "$app/Contents/MacOS/esu-sec"
# Resources, không phải MacOS: codesign coi mọi file trong MacOS là mã phải ký.
mkdir -p "$app/Contents/Resources"
cp third-party/NOTICE.md "$app/Contents/Resources/"
cp assets/AppIcon.icns "$app/Contents/Resources/"
cp -R target/gitleaks "$app/Contents/Resources/gitleaks"
cp scripts/gitleaks.toml "$app/Contents/Resources/gitleaks/"
codesign --force --sign - "$app/Contents/Resources/gitleaks/gitleaks"
if [ -d target/semgrep ]; then
  cp -R target/semgrep "$app/Contents/Resources/semgrep"
  cp scripts/owasp-scan.sh "$app/Contents/Resources/"
  codesign --force --sign - "$app"/Contents/Resources/semgrep/libs/*.dylib "$app/Contents/Resources/semgrep/osemgrep"
fi
cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Esu IDE</string>
<key>CFBundleIdentifier</key><string>ide.esu.app</string>
<key>CFBundleExecutable</key><string>esu</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>${version:-0.1.0}</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
codesign --force --deep --sign - "$app"
du -sh "$app"
