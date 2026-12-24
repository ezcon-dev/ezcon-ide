#!/bin/sh
# Bản phát hành cho macOS: chạy trên cả Apple Silicon và Intel, ký Developer ID, Apple công chứng, đóng DMG vào dist/.
#   sh scripts/release-macos.sh          bản phát hành
#   SIGN=- sh scripts/release-macos.sh   chạy thử: ký tạm nhưng vẫn bật hardened runtime, không gửi gì cho Apple
# Muốn phát hành cả ba hệ điều hành thì chạy scripts/release.sh, script đó gọi script này.
# Khoá nằm ngoài kho mã:
#   ~/keystores/apple                    asc-api.env, AuthKey_<id>.p8, build-keychain.pass (đổi bằng APPLE_KEYS)
#   KEYCHAIN=<đường dẫn>                 keychain chứa chứng chỉ; bỏ trống thì tự tìm trong ~/Library/Keychains
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="target/Esu IDE.app"
dmg="dist/Esu-IDE-$version-macos.dmg"
work=$(mktemp -d "${TMPDIR:-/tmp}/esu-release.XXXXXX")
trap 'rm -rf "$work"' EXIT

# Kiểm tra khoá trước khi biên dịch, để thiếu gì thì biết ngay.
if [ "${SIGN:-}" != - ]; then
  keys=${APPLE_KEYS:-$HOME/keystores/apple}
  # Bỏ qua keychain đăng nhập: mật khẩu của nó là mật khẩu máy, không phải build-keychain.pass.
  if [ -z "${KEYCHAIN:-}" ]; then
    for f in "$HOME"/Library/Keychains/*.keychain-db; do
      case "$f" in */login.keychain-db) continue ;; esac
      security find-identity -v -p codesigning "$f" 2>/dev/null | grep -q '"Developer ID Application: ' || continue
      KEYCHAIN=$f
      break
    done
  fi
  [ "${KEYCHAIN:-}" ] || { echo "Không thấy keychain nào có chứng chỉ Developer ID Application, hãy chỉ ra bằng KEYCHAIN=<đường dẫn>" >&2; exit 1; }
  export KEYCHAIN
  for f in "$keys/asc-api.env" "$keys/build-keychain.pass" "$KEYCHAIN"; do
    [ -f "$f" ] || { echo "Thiếu $f" >&2; exit 1; }
  done
  kid=$(sed -n 's/^ASC_KEY_ID=\([A-Z0-9]*\)$/\1/p' "$keys/asc-api.env" | head -1)
  issuer=$(sed -n 's/^ASC_ISSUER_ID=\([0-9a-f-]*\)$/\1/p' "$keys/asc-api.env" | head -1)
  key="$keys/AuthKey_$kid.p8"
  [ "$kid" ] && [ "$issuer" ] && [ -f "$key" ] || { echo "Không thấy khoá App Store Connect trong $keys" >&2; exit 1; }
  security unlock-keychain -p "$(cat "$keys/build-keychain.pass")" "$KEYCHAIN"
  export SIGN="${SIGN:-$(security find-identity -v -p codesigning "$KEYCHAIN" | sed -n 's/.*"\(Developer ID Application: .*\)"/\1/p' | head -1)}"
  [ "$SIGN" ] || { echo "Không thấy chứng chỉ Developer ID Application trong $KEYCHAIN" >&2; exit 1; }
  cp /bin/echo "$work/probe"
  codesign --force --keychain "$KEYCHAIN" --sign "$SIGN" "$work/probe"
  echo "Ký bằng: $SIGN"
fi

# Gửi Apple kiểm tra. notarytool vẫn trả mã 0 khi bị từ chối, nên phải đọc kết quả.
notarize() {
  xcrun notarytool submit "$1" --wait --output-format json --key "$key" --key-id "$kid" --issuer "$issuer" > "$work/result.json"
  status=$(plutil -extract status raw -o - "$work/result.json")
  [ "$status" = Accepted ] && return
  echo "Apple không công chứng $1: $status" >&2
  xcrun notarytool log "$(plutil -extract id raw -o - "$work/result.json")" --key "$key" --key-id "$kid" --issuer "$issuer" >&2
  exit 1
}

UNIVERSAL=1 sh scripts/bundle.sh
if [ "$SIGN" != - ]; then
  echo "Gửi Apple công chứng app (vài phút)"
  ditto -c -k --norsrc --noextattr --noacl --keepParent "$app" "$work/app.zip"
  notarize "$work/app.zip"
  # Đính kết quả vào app trước khi đóng DMG, để mở được cả khi máy không có mạng.
  xcrun stapler staple "$app"
  spctl --assess --type execute --verbose=2 "$app"
fi

mkdir -p dist "$work/dmg"
ditto --norsrc --noextattr --noacl "$app" "$work/dmg/Esu IDE.app"
ln -s /Applications "$work/dmg/Applications"
[ "$SIGN" != - ] || dmg="target/Esu-IDE-$version-thu.dmg"
rm -f "$dmg"
hdiutil create -quiet -volname "Esu IDE" -srcfolder "$work/dmg" -fs HFS+ -format ULMO "$dmg"
if [ "$SIGN" != - ]; then
  codesign --keychain "$KEYCHAIN" --sign "$SIGN" --timestamp "$dmg"
  echo "Gửi Apple công chứng DMG"
  notarize "$dmg"
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose=2 "$dmg"
else
  echo "BẢN CHẠY THỬ: chưa ký Developer ID, đừng đưa cho người khác." >&2
fi
ls -lh "$dmg"
