#!/bin/sh
# Bước cuối của một bản phát hành, chạy trên máy Mac giữ khoá sau khi workflow release đã tạo bản nháp:
#   sh scripts/release.sh
# Dựng, ký và công chứng bản macOS; tải các file Windows và Linux của bản nháp về để tính checksum; ký checksum;
# đưa DMG và checksum vào bản nháp. Không tự phát hành: xem lại trên GitHub rồi bấm Publish.
set -eu
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
tag="v$version" key=${UPDATE_KEY_FILE:-$HOME/keystores/esu-update.key}
repo=${REPO:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}
stop() { echo "$1" >&2; exit 1; }

# Mã dựng ở đây phải đúng là mã mà workflow đã dựng.
[ -z "$(git status --porcelain)" ] || stop "Còn thay đổi chưa commit, hãy commit hoặc cất đi trước"
there=$(git ls-remote origin "refs/tags/$tag" "refs/tags/$tag^{}" | tail -1 | cut -f1)
[ "$there" ] || stop "Chưa có tag $tag trên GitHub"
[ "$there" = "$(git rev-parse HEAD)" ] || stop "Đang đứng ở commit khác với tag $tag. Chạy: git checkout $tag"
draft=$(gh release view "$tag" --repo "$repo" --json isDraft -q .isDraft 2>/dev/null) || stop "Chưa có bản nháp $tag, đợi workflow release xong"
[ "$draft" = true ] || stop "$tag đã phát hành rồi, hãy tăng phiên bản"
[ -z "$(tr -d '[:space:]' < assets/update.pub)" ] || [ -s "$key" ] || stop "Thiếu khoá cập nhật $key"

work=$(mktemp -d "${TMPDIR:-/tmp}/esu-publish.XXXXXX"); trap 'rm -rf "$work"' EXIT
gh release download "$tag" --repo "$repo" --dir "$work" --pattern "Esu-IDE-$version-*"
for f in windows-x64-setup.exe windows-x64.zip linux-x64.deb linux-x64.tar.xz linux-arm64.deb linux-arm64.tar.xz; do
  [ -s "$work/Esu-IDE-$version-$f" ] || stop "Bản nháp thiếu Esu-IDE-$version-$f"
done
sh scripts/release-macos.sh
cp "dist/Esu-IDE-$version-macos.dmg" "$work/"
(cd "$work" && shasum -a 256 Esu-IDE-* > SHA256SUMS)
if [ -s "$key" ]; then
  "target/Esu IDE.app/Contents/MacOS/esu" sign update "$work/SHA256SUMS" --key "$key"
else
  echo "Chưa có khoá cập nhật: Windows và Linux chỉ báo bản mới, không tự cài. Xem scripts/update-key.sh" >&2
fi
gh release upload "$tag" --repo "$repo" --clobber "$work/Esu-IDE-$version-macos.dmg" "$work"/SHA256SUMS*
echo "Xong. Xem lại rồi bấm Publish:"
gh release view "$tag" --repo "$repo" --json url,assets -q '.url, (.assets[].name)'
