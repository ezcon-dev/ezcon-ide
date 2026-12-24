#!/bin/sh
# Đóng gói "target/Esu IDE.app". Không cài đi đâu, không cần quyền quản trị.
#   sh scripts/bundle.sh                         bản dùng trên máy này, ký tạm
#   UNIVERSAL=1 SIGN="Developer ID Application: …" sh scripts/bundle.sh    bản phát hành (release-macos.sh gọi)
set -eu
cd "$(dirname "$0")/.."
sign=${SIGN:--}
# Commit đang đứng, dấu + khi còn sửa đổi chưa commit.
export ESU_BUILD="$(git rev-parse --short HEAD)$(git diff --quiet HEAD -- . || echo +), $(date +%Y-%m-%d)"
export MACOSX_DEPLOYMENT_TARGET=12.0
if [ "${UNIVERSAL:-}" ]; then
  arch=universal targets="aarch64-apple-darwin x86_64-apple-darwin"
else
  arch= targets="$(rustc -vV | sed -n 's/^host: //p')"
fi
esu= sec=
for t in $targets; do
  cargo build --locked --release -p esu-app --target "$t"
  cargo build --locked --release --manifest-path engines/esu-sec/Cargo.toml --target-dir target/esu-sec --target "$t"
  esu="$esu target/$t/release/esu" sec="$sec target/esu-sec/$t/release/esu-sec"
done
# Semgrep chỉ có bản Apple Silicon; máy Intel dùng được mọi thứ trừ quét OWASP bằng bản đi kèm.
sh scripts/fetch-semgrep.sh macos arm64
sh scripts/fetch-gitleaks.sh macos $arch
sh scripts/fetch-yara.sh macos $arch
app="target/Esu IDE.app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
lipo -create $esu -output "$app/Contents/MacOS/esu"
lipo -create $sec -output "$app/Contents/MacOS/esu-sec"
strip -x "$app/Contents/MacOS/esu" "$app/Contents/MacOS/esu-sec"
# Resources, không phải MacOS: codesign coi mọi file trong MacOS là mã phải ký.
cp LICENSE NOTICE third-party/NOTICE.md assets/AppIcon.icns "$app/Contents/Resources/"
python3 scripts/licenses.py "$app/Contents/Resources/THIRD-PARTY-LICENSES.txt"
cp -R target/gitleaks target/semgrep target/yara-x "$app/Contents/Resources/"
cp scripts/gitleaks.toml "$app/Contents/Resources/gitleaks/"
cat > "$app/Contents/Info.plist" <<P
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Esu IDE</string>
<key>CFBundleIdentifier</key><string>ide.esu.app</string>
<key>CFBundleExecutable</key><string>esu</string>
<key>CFBundleIconFile</key><string>AppIcon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$(git rev-list --count HEAD)</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSAppleEventsUsageDescription</key><string>Esu IDE dùng Finder để chuyển file vào Thùng rác, và chuyển tiếp yêu cầu của chương trình chạy trong terminal.</string>
<key>NSAppTransportSecurity</key><dict><key>NSAllowsArbitraryLoadsInWebContent</key><true/><key>NSAllowsLocalNetworking</key><true/></dict>
</dict></plist>
P
# Ký từ trong ra ngoài. Bản phát hành cần hardened runtime và dấu thời gian thì Apple mới công chứng.
set -- --force --sign "$sign"
[ -z "${UNIVERSAL:-}" ] || set -- "$@" --options runtime
[ "$sign" = - ] || set -- "$@" --timestamp
[ -z "${KEYCHAIN:-}" ] || set -- "$@" --keychain "$KEYCHAIN"
res="$app/Contents/Resources"
codesign "$@" "$res"/semgrep/libs/*.dylib "$app/Contents/MacOS/esu-sec"
# Ba công cụ này biên dịch biểu thức tìm kiếm ra mã máy lúc chạy; hardened runtime cấm việc đó nếu không khai.
# Bản ký tạm không có mã nhóm nên còn phải cho Semgrep nạp thư viện của chính nó.
ent=$(mktemp -d)
allow() {
  out=$1; shift; plutil -create xml1 "$out"
  for k in "$@"; do plutil -insert "com\.apple\.security\.cs\.$k" -bool true "$out"; done
}
allow "$ent/gitleaks" allow-unsigned-executable-memory
if [ "$sign" = - ]; then allow "$ent/semgrep" allow-jit disable-library-validation; else allow "$ent/semgrep" allow-jit; fi
codesign "$@" --entitlements "$ent/gitleaks" "$res/gitleaks/gitleaks" "$res/yara-x/yr"
codesign "$@" --entitlements "$ent/semgrep" "$res/semgrep/osemgrep"
codesign "$@" --entitlements assets/macos.entitlements "$app"
codesign --verify --deep --strict "$app"
# Chạy thật các công cụ sau khi ký: chữ ký hợp lệ chưa chắc chúng còn chạy được.
printf 'import subprocess\nsubprocess.call(x, shell=True)\n' > "$ent/a.py"
printf 'rules:\n- {id: r, languages: [python], severity: ERROR, message: m, pattern-regex: "call(?=.)"}\n' > "$ent/r.yml"
"$res/gitleaks/gitleaks" dir "$ent" -c "$res/gitleaks/gitleaks.toml" --no-banner --log-level error || { echo "Gitleaks không chạy được sau khi ký" >&2; exit 1; }
echo 'rule r { strings: $a = /shell=\w+/ condition: $a }' > "$ent/r.yar"
"$res/yara-x/yr" scan "$ent/r.yar" "$ent/a.py" 2>/dev/null | grep -q "^r " || { echo "YARA-X không chạy được sau khi ký" >&2; exit 1; }
if [ "$(uname -m)" = arm64 ]; then
  "$res/semgrep/osemgrep" scan --experimental --metrics=off --disable-version-check --json --config "$ent/r.yml" "$ent/a.py" 2>/dev/null | grep -q '"check_id"' || { echo "Semgrep không chạy được sau khi ký" >&2; exit 1; }
fi
rm -rf "$ent"
du -sh "$app"
