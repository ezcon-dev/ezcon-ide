#!/bin/sh
# Nạp khoá ký macOS lên GitHub Actions. Chỉ người giữ khoá chạy, một lần cho mỗi kho:
#   sh scripts/github-secrets.sh [chủ/kho]
# Khoá đi thẳng từ file qua gh (mã hoá trước khi gửi), không in ra màn hình. Chúng nằm trong environment
# "release", chỉ nhánh main và tag v* dùng được.
# Cần trong ~/keystores/apple (đổi bằng APPLE_KEYS):
#   developer-id-application.p12, developer-id-application.p12.pass, asc-api.env, AuthKey_<id>.p8
set -eu
cd "$(dirname "$0")/.."
repo=${1:-$(gh repo view --json nameWithOwner -q .nameWithOwner)}
keys=${APPLE_KEYS:-$HOME/keystores/apple}
kid=$(sed -n 's/^ASC_KEY_ID=\([A-Z0-9]*\)$/\1/p' "$keys/asc-api.env" | head -1)
issuer=$(sed -n 's/^ASC_ISSUER_ID=\([0-9a-f-]*\)$/\1/p' "$keys/asc-api.env" | head -1)
for f in "$keys/developer-id-application.p12" "$keys/developer-id-application.p12.pass" "$keys/AuthKey_$kid.p8"; do
  [ -s "$f" ] || { echo "Thiếu $f" >&2; exit 1; }
done
[ "$kid" ] && [ "$issuer" ] || { echo "asc-api.env thiếu ASC_KEY_ID hoặc ASC_ISSUER_ID" >&2; exit 1; }
printf 'Nạp khoá ký lên kho %s, mọi người có quyền ghi vào kho đều có thể ký app bằng khoá này. Tiếp tục? [y/N] ' "$repo"
read -r a; [ "$a" = y ] || exit 1
gh api --silent -X PUT "repos/$repo/environments/release" -F 'deployment_branch_policy[protected_branches]=false' -F 'deployment_branch_policy[custom_branch_policies]=true'
have=$(gh api "repos/$repo/environments/release/deployment-branch-policies" -q '.branch_policies[].name')
echo "$have" | grep -qx main || gh api --silent -X POST "repos/$repo/environments/release/deployment-branch-policies" -f name=main -f type=branch
echo "$have" | grep -qx 'v\*' || gh api --silent -X POST "repos/$repo/environments/release/deployment-branch-policies" -f name='v*' -f type=tag
put() { gh secret set "$1" --repo "$repo" --env release; }
base64 -i "$keys/developer-id-application.p12" | tr -d '\n' | put MACOS_CERT_P12
tr -d '\r\n' < "$keys/developer-id-application.p12.pass" | put MACOS_CERT_PASSWORD
put ASC_KEY_P8 < "$keys/AuthKey_$kid.p8"
printf %s "$kid" | put ASC_KEY_ID
printf %s "$issuer" | put ASC_ISSUER_ID
echo "Xong. Vào tab Actions của kho, chọn release, bấm Run workflow."
