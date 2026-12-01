#!/usr/bin/env bash
# 只读校验本次要上传的 DMG；不运行或安装其中的应用。
set -euo pipefail
dmg=${1:?用法：DMG Rust目标 版本}
case "${2:?缺少 Rust 目标}" in
  aarch64-apple-darwin) expected=arm64 ;;
  x86_64-apple-darwin) expected=x86_64 ;;
  *) echo "非 macOS 发布目标：$2" >&2; exit 1 ;;
esac
version=${3:?缺少版本号}
hdiutil verify "$dmg"
mount=$(mktemp -d "${TMPDIR:-/tmp}/freemail-dmg.XXXXXXXX")
trap 'rmdir "$mount"' EXIT
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$dmg" >/dev/null
trap 'hdiutil detach "$mount" >/dev/null && rmdir "$mount"' EXIT
app="$mount/FreeMail.app"
plist="$app/Contents/Info.plist"
actual_version=$(plutil -extract CFBundleShortVersionString raw -o - "$plist")
binary=$(plutil -extract CFBundleExecutable raw -o - "$plist")
[[ -n "$binary" && "$binary" != */* ]] || { echo "无效的应用程序文件名" >&2; exit 1; }
arch=$(xcrun lipo "$app/Contents/MacOS/$binary" -archs)
[[ "$arch" == "$expected" && "$actual_version" == "$version" ]] || {
  echo "DMG 校验失败：期望 ${expected} v${version}，实际 ${arch} v${actual_version}" >&2
  exit 1
}
codesign --verify --deep --strict "$app"
echo "DMG 校验通过：$binary ($arch, v$actual_version)"
