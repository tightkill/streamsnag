#!/usr/bin/env bash
# 一键产出 Tauri 2 原生外壳的 macOS .app（arm64）。
# daemon release → sidecar 就位 → 图标 → cargo tauri build → ad-hoc 签名。
#
# 自动更新签名：
#   设置 TAURI_SIGNING_PRIVATE_KEY（内容或路径）后，tauri 检测到
#   createUpdaterArtifacts + 私钥会额外产出 拾流.app.tar.gz + .sig（updater 产物）。
#   本地测试可 `set -a; source ~/.tauri/streamsnag.env; set +a` 方式加载，
#   严禁把私钥写进本脚本或任何入库文件。
#   未设置该变量时自动把 createUpdaterArtifacts 降为 false，普通构建行为与从前一致。
#
# 版本注入：CI 打 tag 时设置 APP_VERSION（tag 去掉 v 前缀），
#   会同步写入 tauri.conf.json（--config 内联 patch）与 workspace Cargo.toml，
#   避免 tag / Cargo.toml / tauri.conf.json 三处漂移。
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
SHELL_DIR="$ROOT/crates/shell"
OUT_DIR="$ROOT/dist-tauri"
APP_NAME="拾流"
TRIPLE="aarch64-apple-darwin"

export PATH="$HOME/.cargo/bin:$PATH"

# ---- updater 签名与版本注入 ----
HAS_KEY=0
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] || [ -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  HAS_KEY=1
  # 私钥无密码时也要显式 export 空串，避免 tauri 进入交互式询问
  export TAURI_SIGNING_PRIVATE_KEY_PASSWORD="${TAURI_SIGNING_PRIVATE_KEY_PASSWORD:-}"
  echo "==> 已启用 updater 签名（将产出 .app.tar.gz + .sig）"
else
  echo "==> 未设置 TAURI_SIGNING_PRIVATE_KEY，跳过更新产物（普通构建）"
fi

# aria2c 可选随包分发：优先用 NM3_ARIA2_BIN / PATH 里的 aria2c；
# 只有不依赖 Homebrew 动态库（自包含）或显式 NM3_BUNDLE_ARIA2=1 时才打进 .app。
ARIA2_SRC="${NM3_ARIA2_BIN:-$(command -v aria2c || true)}"
BUNDLE_ARIA2=0
if [ -n "$ARIA2_SRC" ] && [ -x "$ARIA2_SRC" ]; then
  if [ "${NM3_BUNDLE_ARIA2:-0}" = "1" ]; then
    BUNDLE_ARIA2=1
  elif ! otool -L "$ARIA2_SRC" 2>/dev/null | grep -Eq '/opt/homebrew/|/usr/local/(opt|Cellar)/'; then
    BUNDLE_ARIA2=1
  else
    echo "==> 检测到 aria2c 依赖 Homebrew 动态库，跳过随包分发（仍可在运行时用 PATH/数据目录 bin 找到）"
  fi
fi
if [ "$BUNDLE_ARIA2" = "1" ]; then
  echo "==> 将随包分发 aria2c：$ARIA2_SRC"
fi

# 组装 --config 内联 patch：版本注入 + createUpdaterArtifacts 开关 + 端点覆盖
CONFIG_JSON="{"
if [ -n "${APP_VERSION:-}" ]; then
  CONFIG_JSON+="\"version\":\"${APP_VERSION}\","
  # workspace 版本同步（daemon 的 health.version 读 CARGO_PKG_VERSION）。
  # app/Cargo.toml 里只有 [workspace.package] 一处 version = 行，全局替换安全。
  # 用绝对路径规避本地环境里 PATH 上可能存在的非 BSD sed shim
  /usr/bin/sed -i '' -E "s/^version = \".*\"/version = \"${APP_VERSION}\"/" "$ROOT/Cargo.toml"
  echo "==> 版本注入：${APP_VERSION}（tauri.conf.json + workspace Cargo.toml）"
fi
if [ "$HAS_KEY" = 1 ]; then
  BUNDLE_CFG="\"createUpdaterArtifacts\":true"
else
  # 无私钥时必须关掉，否则 tauri build 会因缺签名私钥直接报错
  BUNDLE_CFG="\"createUpdaterArtifacts\":false"
fi
if [ "$BUNDLE_ARIA2" = "1" ]; then
  BUNDLE_CFG="$BUNDLE_CFG,\"externalBin\":[\"binaries/nm3u8dl-daemon\",\"binaries/aria2c\"]"
fi
CONFIG_JSON+="\"bundle\":{${BUNDLE_CFG}}"
# 本地端到端联调：临时把 endpoints 指向本地静态服务器（不入库，随进程结束失效）。
# http 端点必须同时打开 dangerousInsecureTransportProtocol，否则 updater 插件
# 初始化时直接报「endpoint must use a secure protocol like https」。
if [ -n "${NM3_UPDATE_ENDPOINT:-}" ]; then
  UPD_CFG="{\"endpoints\":[\"${NM3_UPDATE_ENDPOINT}\"]}"
  if [[ "${NM3_UPDATE_ENDPOINT}" == http://* ]]; then
    UPD_CFG="{\"endpoints\":[\"${NM3_UPDATE_ENDPOINT}\"],\"dangerousInsecureTransportProtocol\":true}"
  fi
  CONFIG_JSON+=",\"plugins\":{\"updater\":${UPD_CFG}}"
  echo "==> 更新端点覆盖（仅本次构建）：${NM3_UPDATE_ENDPOINT}"
fi
CONFIG_JSON+="}"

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
if [ "$BUNDLE_ARIA2" = "1" ]; then
  cp "$ARIA2_SRC" "$SHELL_DIR/binaries/aria2c-$TRIPLE"
  chmod 755 "$SHELL_DIR/binaries/aria2c-$TRIPLE"
else
  rm -f "$SHELL_DIR/binaries/aria2c-$TRIPLE"
fi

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
cargo tauri build --bundles app --target "$TRIPLE" --config "$CONFIG_JSON"
APP="$ROOT/target/$TRIPLE/release/bundle/macos/$APP_NAME.app"
[ -d "$APP" ] || { echo "找不到打包产物 $APP" >&2; exit 1; }

echo "==> 5/5 组装到 dist-tauri 并签名"
mkdir -p "$OUT_DIR"
rm -rf "$OUT_DIR/$APP_NAME.app"
cp -a "$APP" "$OUT_DIR/$APP_NAME.app"
APP="$OUT_DIR/$APP_NAME.app"
xattr -dr com.apple.quarantine "$APP" 2>/dev/null || true
# Developer ID 预留接入点：将来配置了 APPLE_SIGNING_IDENTITY（分发签名）后，
# Tauri 打包阶段已用真身份签好，这里必须跳过 ad-hoc 重签（否则会覆盖真签名）；
# 公证在签名后追加：xcrun notarytool submit <zip> --apple-id ... --team-id ... --wait
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  echo "==> 检测到 APPLE_SIGNING_IDENTITY，跳过 ad-hoc 重签（保留 Tauri 的分发签名）"
  codesign --verify --deep --strict "$APP" 2>/dev/null || true
else
  codesign --force --deep --sign - "$APP"
  codesign --verify --deep --strict "$APP" 2>/dev/null || true
fi

echo ""
echo "完成：$APP"
echo "sidecar: $(ls -1 "$APP/Contents/MacOS/" | grep -iE 'nm3u8dl|aria2' | tr '\n' ' ')"
echo "双击即可启动；首次引导下载内核与 ffmpeg。"
echo "回归时可用 NM3U8DL_DATA_DIR=/tmp/nm3-tauri-test open \"$APP\" 指向临时数据目录。"
