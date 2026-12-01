#!/usr/bin/env bash
# 只由手动打包流程的最后一个作业调用，凭据使用该作业的 GITHUB_TOKEN。
set -euo pipefail
: "${COMMIT:?}" "${VERSION:?}" "${GH_REPO:?}"
(cd packages && sha256sum --check SHA256SUMS)
tag="v$VERSION"
if gh release view "$tag" --repo "$GH_REPO" >/dev/null 2>&1; then
  echo "::error::版本 $tag 已存在，不覆盖已有发布。" >&2
  exit 1
fi
guide=$(node scripts/package-release.mjs notes "$VERSION" "$GH_REPO")
gh auth setup-git --hostname github.com
node scripts/package-release.mjs ensure-tag "$VERSION" "$COMMIT" origin
args=(--repo "$GH_REPO" --verify-tag --title "FreeMail $tag" --generate-notes --notes "$guide")
if [[ "${VERSION%%+*}" == *-* ]]; then args+=(--prerelease --latest=false); fi
# gh 在草稿中上传所有文件，最后才公开；不重写之前的发布或资产。
gh release create "$tag" packages/* "${args[@]}"
