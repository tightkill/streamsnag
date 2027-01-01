# 拾流（StreamSnag）

基于 [N_m3u8DL-RE](https://github.com/nilaoda/N_m3u8DL-RE)（流媒体）+ [aria2](https://aria2.github.io/)（HTTP / 磁力 BT）的 macOS 多引擎可视化下载器。
本地守护进程 + React 前端 + Tauri 原生外壳，统一任务中心打通「识别 → 解析/选流 → 下载 → 进度 → 取消 → 续传」全链路。

## 界面预览

> 截图来自本地构建，界面随系统或手动切换浅色 / 深色主题。

| 任务中心（浅色） | 任务中心（深色） |
| --- | --- |
| ![任务中心 · 浅色](./screenshots/tasks-light.png) | ![任务中心 · 深色](./screenshots/tasks-dark.png) |
| **新建任务**：粘贴链接 / 导入 .torrent / cURL / 请求头与网络出口 | **P2P / 动态 Tracker**：手动列表 + 远程订阅，展示来源状态与示例 |
| ![新建任务](./screenshots/newtask.png) | ![动态 Tracker 订阅](./screenshots/trackers.png) |
| **外观与主题**：跟随系统 / 浅色 / 深色即时切换 | **首次引导**：引擎依赖检查与一键安装 |
| ![外观与主题](./screenshots/appearance.png) | ![首次引导](./screenshots/onboarding.png) |

## 功能特性

- **多协议下载**：统一任务中心 + 两种执行引擎——流媒体（m3u8 / MPD）用 N_m3u8DL-RE；普通 HTTP/HTTPS 文件与磁力/BT/.torrent 由常驻 aria2 引擎负责（多连接、Range 断点续传、请求头、限速、DHT/PEX、做种设置、手动 + 远程订阅动态 Tracker 列表；支持拖拽/选择 `.torrent` 文件并预览文件清单）
- **动态 Tracker 列表**：设置页「P2P / BT」可填写远程订阅地址与自动更新间隔（小时），定时拉取纯文本 Tracker 列表并缓存到本机，手动列表与订阅缓存合并去重后注入新建 BT / 磁力任务的 `bt-tracker`；支持「立即更新」并展示各来源成功/失败与条目数
- **新建任务与设置导航**：新建任务弹窗以链接输入区为核心（内嵌粘贴 / 导入种子 / cURL / 请求头入口与网络出口），设置页二级导航改为分组卡片 + 图标，并把「内核」合并进「引擎与内核」一页
- **外观与主题**：支持跟随系统 / 浅色 / 深色主题（设置 → 外观，即时切换并保存在本机），播放器弹窗、选流分片、高级参数与目录选择弹层均按同一套设计规范排版，并带骨架屏、加载指示与克制的过渡动效
- **引擎与引导**：设置页「引擎与内核」和首次引导统一检查流媒体内核、ffmpeg 与 aria2；aria2 支持用 Homebrew 一键安装或导入本机 `aria2c` 二进制到数据目录 `bin/`，缺失引擎会给出明确指引而不阻塞其他下载类型
- **链接识别**：粘贴链接先统一识别类型（m3u8/MPD、普通文件、magnet）；HTTP 文件自动嗅探清单魔数、Content-Disposition 文件名与分段支持，`text/html` 会提示确认，带 Cookie/Authorization 的跨域重定向会被拦截
- **解析与选流**：粘贴 m3u8 / mpd 链接解析，多码率轨道按视频 / 音频 / 字幕分组勾选；解析后展示每条轨道的分片数、总时长、加密状态与分片明细；也支持拖入本地播放列表文件
- **浏览器 Cookie 链接**：支持粘贴浏览器「Copy as cURL」，自动提取 URL 与 Cookie / Referer / User-Agent 等请求头，解析与下载全程携带
- **在线播放**：解析选流后可直接内嵌预览 HLS（daemon 本地代理分片与密钥，沿用请求头与代理出口），支持合成选中音频/字幕组；前端内置 hls.js（MSE）播放并在不可用时回退原生 HLS，播放前预检并展示真实错误；DASH 暂不支持在线播放
- **下载与队列**：并发队列（可调上限、排队补位）、任务级线程数、实时进度（文件系统字节数统计，跨内核版本稳定）；支持批量暂停 / 继续 / 删除与状态筛选
- **断点续传**：中断 / 失败 / 取消后可续传，复用已落盘分片；可选启动时自动续传
- **代理分流**：按域名规则分流（`direct` / `system` / `http(s)` / `socks5`），兜底模式 + 一次性任务级覆盖，解析与下载走同一出口
- **高级参数（Phase 1 + 2）**：类型化映射 N_m3u8DL-RE 常用参数（下载重试、超时、限速、命名模板、分片范围引导输入、字幕格式、解密密钥与引擎、自定义 `-sv/-sa/-ss` 表达式、直播录制控制、`-M` 混流器/保留选项、`--mux-import` 外部音轨/字幕），设置页全局默认 + 任务级覆盖，daemon 统一校验
- **直播录制**：识别直播流并在任务卡展示「录制中 / 直播」状态，支持录制时长上限、刷新间隔、首次分片数、实时合并、管道实时混流等控制
- **混流**：mp4 / mkv / 不混流可选；「退出码 0 但无产物」判定为失败，失败任务可换格式继续
- **原生外壳**（Tauri 2）：原生窗口、托盘、菜单栏（⌘N / ⌘,）、关窗后台下载、系统通知、原生目录选择、deep link（`streamsnag://open?url=…`）、剪贴板预填
- **应用内自动更新**：启动静默检查（可关）+ 设置页手动检查，后台下载带进度与速度，minisign 校验后替换 .app 并提示重启；不可用时降级为「前往下载页」外链
- **首次引导**：内核与 ffmpeg 一键安装（多下载源、sha256 校验、架构体检）

## 架构

```
app/
├── Cargo.toml                  # Rust workspace
├── web/                        # Vite + React 前端（构建产物编译期嵌入 daemon 二进制）
│   ├── src/views/              # 任务 / 新建 / 设置 / 引导
│   ├── src/components/         # 侧边栏 / 任务卡 / 选流表 / 目录选择
│   ├── src/api.ts              # HTTP 契约封装
│   └── src/useEvents.ts        # WebSocket 事件 + 断线重连
├── scripts/                    # build-tauri.sh（一键 .app）/ build-app.sh / make_icon.py
├── assets/                     # 图标源（AppIcon.png + 矢量源）
└── crates/
    ├── daemon/                 # 本地守护进程（axum，单二进制，内嵌前端）
    │   ├── api/                # health / inspect / probe / jobs / kernels / ffmpeg / events / onboarding
    │   ├── kernel/             # 内核参数构造、PTY 驱动、进度、版本管理与校验
    │   ├── aria2.rs            # aria2 进程/RPC 管理（常驻、session、P2P 设置）
    │   ├── aria2_runner.rs     # HTTP / 磁力任务执行（元数据 followedBy、产物收集）
    │   └── scheduler.rs 等     # 队列调度、按引擎分发、代理分流、任务持久化
    └── shell/                  # Tauri 外壳：sidecar 托管、托盘、菜单、深链、目录面板
```

daemon 绑定 `127.0.0.1` 随机端口，token + Host 校验鉴权；`.app` 内壳拉起 daemon 子进程、
就绪后导航 WebView，退出时回收（SIGTERM → 3 秒兜底 SIGKILL）。

## 快速开始

### 源码构建

```bash
# 1. 前端（产物会被编译期嵌入二进制）
cd app/web && npm install && npm run build && cd ..

# 2. 编译
cargo build --release

# 3. 启动（浏览器自动打开 http://127.0.0.1:<随机端口>/?token=...）
./target/release/nm3u8dl-daemon --kernel /path/to/N_m3u8DL-RE
```

内核查找顺序：`--kernel` → `$NM3U8DL_KERNEL` → `<data-dir>/kernels/current` → 最新版本目录 → `PATH`。

HTTP / 磁力引擎（aria2）查找顺序：`$NM3_ARIA2` → `<data-dir>/bin/aria2c` → 与 daemon 同目录的内置 `aria2c` → `PATH` → `/opt/homebrew/bin` 等常见路径。
macOS 上可直接 `brew install aria2`。

| 参数 | 作用 |
|---|---|
| `--port <N>` | 固定端口，默认 0（随机） |
| `--no-open` | 不自动开浏览器 |
| `--kernel <PATH>` | 指定内核二进制 |
| `--data-dir <DIR>` | 覆盖数据目录（默认 `~/Library/Application Support/com.streamsnag.desktop/`，也可用 `NM3U8DL_DATA_DIR`） |
| `--app-mode` | 启动器模式：拉起 daemon 子进程、退出时回收 |
| `--daemon` | 作为服务运行（壳内子进程使用） |

前端热更新开发：

```bash
cd app/web
NM3U8DL_DAEMON=http://127.0.0.1:<daemon端口> npm run dev   # /api 自动代理
```

### 端到端测试脚本

仓库自带可重复运行的端到端脚本（Python 3.9+ 标准库，需要先编译 daemon 二进制）：

```bash
# 1) 真实 BT 本地 swarm：内置 HTTP tracker + 真实 aria2c 做种，
#    拾流通过 magnet 下载，覆盖 元数据 followedBy、暂停/继续、多文件产物与 .torrent 导入
python3 app/scripts/test-bt-swarm.py \
  --daemon-bin app/target/debug/nm3u8dl-daemon --aria2c /opt/homebrew/bin/aria2c
```

脚本使用独立临时数据目录启动 daemon，不触碰正式配置。

### 打包 macOS .app

```bash
cd app
./scripts/build-tauri.sh      # 产出 dist-tauri/拾流.app（arm64，ad-hoc 签名）

# 需要 updater 更新产物（.app.tar.gz + .sig）时，先加载签名私钥（不入库）：
set -a; source ~/.tauri/streamsnag.env; set +a   # 内容见下方「更新签名私钥」
./scripts/build-tauri.sh
```

脚本流程：构建前端 → daemon release → sidecar 就位 → 生成图标 → `cargo tauri build` → ad-hoc 签名。
`.app` 不预装内核与 ffmpeg，首次引导下载到数据目录。aria2c 若为自包含二进制（不依赖 Homebrew 动态库，或设置 `NM3_BUNDLE_ARIA2=1` / `NM3_ARIA2_BIN`）会一并打进 `.app`，否则运行时从数据目录 `bin/`、`PATH` 或 Homebrew 路径查找。
本地联调更新链路可用 `NM3_UPDATE_ENDPOINT=http://127.0.0.1:8931/latest.json` 临时覆盖更新端点。

### CI 自动构建

GitHub Actions（`.github/workflows/build.yml`）在 push / PR 时自动构建 macOS arm64 `.app` 并上传 artifact；
推送 `v*` 标签时自动创建 Release 并附 4 个 assets：

| Asset | 用途 |
|---|---|
| `StreamSnag-macos-arm64.zip` | 人手下载安装 |
| `拾流.app.tar.gz` | 应用内 updater 自动下载 |
| `拾流.app.tar.gz.sig` | minisign 签名 |
| `latest.json` | updater 版本清单（endpoints 指向它） |

tag 以外的普通构建没有签名私钥时自动降级为普通构建（不产出更新包，行为与从前一致）。

### 更新签名私钥

应用内自动更新用 minisign 私钥签更新包（`cargo tauri signer generate -w ~/.tauri/streamsnag.key` 生成）：

- **私钥绝不入库**：存在 `~/.tauri/streamsnag.key`（仓库外）；CI 经 GitHub Secrets 注入
  `TAURI_SIGNING_PRIVATE_KEY`（私钥文件内容）与 `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`（当前为空串）。
- **丢失后果严重**：私钥或密码丢失后，所有已发布版本都无法再收到应用内更新（签名校验不过），
  用户只能手动重新下载安装。请把 `~/.tauri/streamsnag.key` 备份到安全的密码管理器 / 离线存储。
- 公钥在 `tauri.conf.json` 的 `plugins.updater.pubkey` 里（公开无妨，换私钥必须同步换公钥并重新发布）。

## 使用要点

- **代理分流**：设置 → 网络与代理。兜底模式只对未命中规则的链接生效；域名规则从上到下先命中先用；
  新建任务可对单次解析/下载覆盖出口。解析被 403 拦截时可一键换浏览器 UA 重试、填写 Cookie/Referer，
  或把解析出口切成强制直连（部分站点绑定出口 IP）。
- **ffmpeg**：候选顺序 `<data-dir>/bin/ffmpeg` → `/opt/homebrew/bin` → `/usr/local/bin` → `/usr/bin`，
  架构优先（arm64 优先于走 Rosetta 的 x86_64）。缺失或架构不匹配可在设置内一键安装静态 arm64 版。
- **临时文件**：分片与解析缓存存在数据目录内；下载成功且开启「完成后清理」自动删除；
  取消/中断保留供续传；「清理全部临时文件」会跳过正在运行的任务。
- **`Too many open files`**：设置里把「目标上限」调到 8192+，或将合并方式改为 `concat 清单` / 勾选纯二进制拼接。
- **删除运行中任务**会被拒绝（409），需先停止。

## Roadmap

- 自动更新已落地（tauri-plugin-updater）；ad-hoc 签名下如安装环节被系统拦截，
  会自动降级为「前往下载页」外链。Developer ID 签名 + 公证为后续独立任务，
  CI 与 build-tauri.sh 已预留接入点（见 build.yml 注释块）
- 局域网模式（绑 `0.0.0.0` + 强制 token）
- DRM 流（`--key` / mp4decrypt）的 UI 与依赖管理

## 已知取舍

- **进度靠文件系统统计**：跨内核版本稳，但拿不到每轨明细与精确 ETA；分片缺 `Content-Length` 时分母为估算值，百分比随样本收敛
- **解析结果存内存**：daemon 重启后需重新解析（任务记录不受影响）
- **不支持 DRM**：需要 `--key` 的场景未做 UI
- **仅 macOS**：用到 PTY、`open` 命令等；Linux 基本可用，Windows 需另做
- **分发签名**：当前 ad-hoc 签名仅保证本机可运行，对外分发需 Developer ID 签名 + 公证

## License

MIT
