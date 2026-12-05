#!/usr/bin/env bash
# 一键产出可双击运行的 macOS .app（arm64）。
# 前端 → release 二进制 → 组装 bundle → 图标 → ad-hoc 签名。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
APP_NAME="拾流"
OUT_DIR="$ROOT/dist"
APP="$OUT_DIR/$APP_NAME.app"
IDENTIFIER="com.streamsnag.desktop"
VERSION="$(awk '/^version = / { gsub(/"/, "", $3); print $3; exit }' "$ROOT/Cargo.toml")"

export PATH="$HOME/.cargo/bin:$PATH"

echo "==> 1/4 构建前端（产物会被 rust-embed 打进二进制）"
cd "$ROOT/web"
if [ ! -d node_modules ]; then npm install; fi
npm run build

echo "==> 2/4 构建 release daemon"
cd "$ROOT"
cargo build --release
BIN="$ROOT/target/release/nm3u8dl-daemon"
[ -x "$BIN" ] || { echo "找不到 $BIN" >&2; exit 1; }

echo "==> 3/4 组装 $APP_NAME.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/nm3u8dl-daemon"
chmod 755 "$APP/Contents/MacOS/nm3u8dl-daemon"

if [ ! -f "$ROOT/assets/AppIcon.png" ]; then
  python3 "$ROOT/scripts/make_icon.py" >/dev/null
fi
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
trap 'rm -rf "$(dirname "$ICONSET")"' EXIT
ICONS=(
  "icon_16x16.png:16" "icon_16x16@2x.png:32"
  "icon_32x32.png:32" "icon_32x32@2x.png:64"
  "icon_128x128.png:128" "icon_128x128@2x.png:256"
  "icon_256x256.png:256" "icon_256x256@2x.png:512"
  "icon_512x512.png:512" "icon_512x512@2x.png:1024"
)
for entry in "${ICONS[@]}"; do
  name="${entry%%:*}"
  size="${entry##*:}"
  sips -z "$size" "$size" "$ROOT/assets/AppIcon.png" --out "$ICONSET/$name" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key>
  <string>nm3u8dl-desktop</string>
  <key>CFBundleDisplayName</key>
  <string>$APP_NAME</string>
  <key>CFBundleIdentifier</key>
  <string>$IDENTIFIER</string>
  <key>CFBundleExecutable</key>
  <string>nm3u8dl-daemon</string>
  <key>CFBundleIconFile</key>
  <string>AppIcon</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$VERSION</string>
  <key>CFBundleVersion</key>
  <string>$VERSION</string>
  <key>LSMinimumSystemVersion</key>
  <string>11.0</string>
  <key>LSUIElement</key>
  <true/>
  <key>NSHighResolutionCapable</key>
  <true/>
</dict>
</plist>
PLIST
plutil -lint "$APP/Contents/Info.plist" >/dev/null

echo "==> 4/4 ad-hoc 签名（开源分发请替换为 Developer ID + 公证）"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP" 2>/dev/null || true

echo ""
echo "完成：$APP"
echo "双击即可启动；首次打开会自动打开浏览器，内核与 ffmpeg 由首次引导下载。"
echo "回归时可用 NM3U8DL_DATA_DIR=/tmp/nm3-app-test open \"$APP\" 指向临时数据目录。"
