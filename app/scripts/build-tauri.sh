#!/usr/bin/env bash
# 一键产出 Tauri 2 原生外壳的 macOS .app（arm64）。
# daemon release → sidecar 就位 → 图标 → cargo tauri build → ad-hoc 签名。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SHELL_DIR="$ROOT/crates/shell"
OUT_DIR="$ROOT/dist-tauri"
APP_NAME="拾流"
TRIPLE="aarch64-apple-darwin"

export PATH="$HOME/.cargo/bin:$PATH"

echo "==> 0/5 构建前端（daemon 的 rust-embed 会打包 web/dist）"
cd "$ROOT/web"
if [ ! -d node_modules ]; then npm install; fi
npm run build

echo "==> 1/5 构建 daemon release"
cd "$ROOT"
cargo build --release -p nm3u8dl-daemon
BIN="$ROOT/target/release/nm3u8dl-daemon"
[ -x "$BIN" ] || { echo "找不到 $BIN" >&2; exit 1; }

echo "==> 2/5 放置 sidecar（Tauri 按 target triple 自动选）"
mkdir -p "$SHELL_DIR/binaries"
cp "$BIN" "$SHELL_DIR/binaries/nm3u8dl-daemon-$TRIPLE"
chmod 755 "$SHELL_DIR/binaries/nm3u8dl-daemon-$TRIPLE"

echo "==> 3/5 生成图标"
if [ ! -f "$ROOT/assets/AppIcon.png" ]; then
  python3 "$ROOT/scripts/make_icon.py" >/dev/null
fi
cp "$ROOT/assets/AppIcon.png" "$SHELL_DIR/icons/icon.png"
ICONSET="$(mktemp -d)/AppIcon.iconset"
mkdir -p "$ICONSET"
for entry in \
  "icon_16x16.png:16" "icon_16x16@2x.png:32" \
  "icon_32x32.png:32" "icon_32x32@2x.png:64" \
  "icon_128x128.png:128" "icon_128x128@2x.png:256" \
  "icon_256x256.png:256" "icon_256x256@2x.png:512" \
  "icon_512x512.png:512" "icon_512x512@2x.png:1024"; do
  name="${entry%%:*}"; size="${entry##*:}"
  sips -z "$size" "$size" "$ROOT/assets/AppIcon.png" --out "$ICONSET/$name" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$SHELL_DIR/icons/icon.icns"
rm -rf "$(dirname "$ICONSET")"

echo "==> 4/5 Tauri 打包"
cd "$SHELL_DIR"
cargo tauri build --bundles app --target "$TRIPLE"
APP="$ROOT/target/$TRIPLE/release/bundle/macos/$APP_NAME.app"
[ -d "$APP" ] || { echo "找不到打包产物 $APP" >&2; exit 1; }

echo "==> 5/5 组装到 dist-tauri 并 ad-hoc 签名"
mkdir -p "$OUT_DIR"
rm -rf "$OUT_DIR/$APP_NAME.app"
cp -a "$APP" "$OUT_DIR/$APP_NAME.app"
APP="$OUT_DIR/$APP_NAME.app"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP" 2>/dev/null || true

echo ""
echo "完成：$APP"
echo "sidecar: $(ls -1 "$APP/Contents/MacOS/" | grep -i nm3u8dl | tr '\n' ' ')"
echo "双击即可启动；首次引导下载内核与 ffmpeg。"
echo "回归时可用 NM3U8DL_DATA_DIR=/tmp/nm3-tauri-test open \"$APP\" 指向临时数据目录。"
