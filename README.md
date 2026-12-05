# 拾流（StreamSnag）

基于 N_m3u8DL-RE 的 macOS 可视化下载器。当前是 **M1**：
本地守护进程 + React 前端，已打通「解析 → 选流 → 下载 → 进度 → 取消 → 续传 → 任务持久化 → 内核校验 → 按域名分流代理」全链路。

> **品牌更名（2026-12-05）**：显示名 N_m3u8DL Desktop → **拾流（StreamSnag）**，
> bundle id `com.nm3u8dl.desktop` → `com.streamsnag.desktop`，深链 scheme 新增
> `streamsnag://`（旧 `nm3u8dl://` 仍兼容），数据目录改为
> `~/Library/Application Support/com.streamsnag.desktop/`——**首次启动自动整体搬移旧目录**
> （内核/ffmpeg/任务/设置全保留，运行中任务转中断可续传）。
> 内部标识（crate/二进制名 `nm3u8dl-*`、私有协议 `nm3u8dl-shell://`、环境变量
> `NM3U8DL_DATA_DIR`）保持不变，只改用户可见面。

```
app/
├── Cargo.toml                     # workspace
├── web/                           # Vite + React 前端（构建产物被打进二进制）
│   ├── src/App.tsx                # 外壳：侧边栏 + 视图切换 + 引导弹窗
│   ├── src/views/                 # TasksView / NewTaskForm / SettingsView / OnboardingView
│   ├── src/components/            # Sidebar / TaskCard / StreamPicker / DirPicker
│   ├── src/api.ts  types.ts       # 契约类型与请求封装
│   └── src/useEvents.ts           # WebSocket 事件 + 断线重连
├── scripts/                       # build-app.sh（一键 .app）/ make_icon.py（图标源）
├── assets/AppIcon.png             # .app 图标源图
└── crates/daemon/                 # 本地守护进程（单二进制，内嵌前端）
    ├── build.rs                   # dist 缺失时生成占位页，避免编译失败
    └── src/
        ├── main.rs                # 启动、随机端口、runtime.json、开浏览器
        ├── app_mode.rs            # .app 启动器：拉起子进程、读 runtime.json、退出时回收
        ├── config.rs              # 数据目录、token、内核定位
        ├── auth.rs                # Host 校验 + token + cookie
        ├── state.rs               # 任务/解析记录、事件广播、解析中标记
        ├── model.rs               # 对外 DTO
        ├── error.rs               # 统一错误格式
        ├── api/                   # health/probe/jobs/fs/kernels/events/onboarding
        ├── kernel/
        │   ├── args.rs            # 参数构造（选择器、防挂死参数）
        │   ├── meta.rs            # meta.json 解析（BOM、两种形状）
        │   ├── progress.rs        # 字节统计、ANSI 剥离
        │   ├── runner.rs          # PTY 驱动、进度、取消、收尾
        │   ├── manager.rs         # 版本检查、下载、sha256、原子切换
        │   └── mod.rs             # 版本探测、RID
        └── web/index.html         # 无构建步骤的调试 UI
```

接口契约见 [`../docs/API契约.md`](../docs/API契约.md)，方案分析见 [`../docs/macOS-GUI-技术方案.md`](../docs/macOS-GUI-技术方案.md)。

---

## 跑起来

```bash
# 1. 先构建前端（产物会被编译期嵌入二进制）
cd web && npm install && npm run build && cd ..

# 2. 编译（首次约 1–3 分钟，依赖走 rsproxy 镜像）
cargo build --release

# 3. 启动：指定内核二进制；不指定则依次找
#    --kernel > $NM3U8DL_KERNEL > kernels/current > kernels/最新版本 > PATH
./target/release/nm3u8dl-daemon \
  --kernel /path/to/N_m3u8DL-RE \
  --data-dir /tmp/nm3        # 可选，默认 ~/Library/Application Support/com.nm3u8dl.desktop

# 4. 浏览器会自动打开 http://127.0.0.1:<随机端口>/?token=...
#    端口和 token 也写在 <data-dir>/runtime.json
```

常用参数：

| 参数 | 作用 |
|---|---|
| `--port <N>` | 固定端口，默认 0（随机） |
| `--no-open` | 不自动开浏览器 |
| `--kernel <PATH>` | 指定内核二进制 |
| `--data-dir <DIR>` | 覆盖数据目录（调试时很实用；也可用 `NM3U8DL_DATA_DIR`） |
| `--app-mode` | 启动器模式：拉起 daemon 子进程、开浏览器、退出时回收子进程 |
| `--daemon` | 强制作为服务运行（`.app` 内部子进程使用） |
| `--print-token` | 打印当前 token 后退出 |

前端改动的迭代：

```bash
cd web && NM3U8DL_DAEMON=http://127.0.0.1:<daemon端口> npm run dev   # 热更新，/api 自动代理
npm run build && cd .. && cargo build   # 要发布时再嵌进二进制
```

无界面冒烟测试：

```bash
P=$(python3 -c "import json;print(json.load(open('/tmp/nm3/runtime.json'))['port'])")
T=$(python3 -c "import json;print(json.load(open('/tmp/nm3/runtime.json'))['token'])")

curl -s "http://127.0.0.1:$P/api/health"
curl -s -H "X-Token: $T" -H 'Content-Type: application/json' \
  -X POST "http://127.0.0.1:$P/api/probe" \
  -d '{"url":"https://devstreaming-cdn.apple.com/videos/streaming/examples/bipbop_adv_example_hevc/master.m3u8"}'
```

---

## 首次使用引导（Onboarding）

删除数据目录后启动会弹 4 步向导：**欢迎 → 依赖检查 → 保存目录 → 完成**。

- 检测走 `GET /api/onboarding`：内核是否存在/版本、ffmpeg 是否存在/架构/是否需要 Rosetta、
  默认保存目录是否存在且可写（真写临时文件验证）；
- 缺失时点「一键安装」：内核走 `POST /api/kernels/install`，ffmpeg 走
  `POST /api/system/ffmpeg/install`，都复用既有下载逻辑与 `transfer` WebSocket 进度；
  ffmpeg 下载源在引导里选完即存（自动/官方/清华/阿里/腾讯/科大/华为/自定义）；
- 保存目录用 `DirPicker` 或 `POST /api/onboarding/prepare-dir` 自动创建 `~/Movies`；
- 点「跳过引导」或「开始使用」后不再自动弹出；设置页右上角有「重新运行引导」。

状态保存在 `settings.json` 的 `onboarding: { completed, skippedAt, completedAt }`，
`skippedAt != null` 也视为已 dismiss。接口契约见 `docs/API契约.md §6.96`。

---

## 打包 macOS .app

```bash
cd /Users/tk/Downloads/N_m3u8DL/app
./scripts/build-app.sh
# 产物：app/dist/拾流.app
```

脚本做四件事：构建前端 → `cargo build --release` → 组装 bundle（Info.plist +
`AppIcon.icns` + 单二进制）→ ad-hoc 签名。`.app` 里**不预装内核与 ffmpeg**，
首次引导会下载到 Application Support，和命令行版共用同一套数据目录。

打包方案对比（最终选第 1 种）：

| 方案 | 新增依赖 | 原生窗口 | 结论 |
|---|---|---|---|
| 薄启动器 `.app`（daemon 内置 `--app-mode`） | 无 | 浏览器 | ✅ 与现有架构完全一致，零新增运行时依赖 |
| Tauri 2 sidecar | Tauri 工具链 + WebView | 是 | UI 更原生，但构建链与 IPC 改造成本高，留作后续 |
| Swift/AppleScript 壳 | Swift 或脚本 | 浏览器 | 可行，但进程管理要多写一套；内置模式更省事 |

运行机制：Finder 双击后，bundle 里的二进制因路径含 `Contents/MacOS/` 自动进入启动器模式，
spawn 一个 `--daemon --no-open` 子进程；等 `runtime.json` 出现后用 `open` 打开带 token 的 URL；
收到 SIGTERM/SIGINT（退出 app）时给子进程发信号，3 秒不退再 SIGKILL。
`LSUIElement=true`，所以 Dock 里不常驻图标。回归验证时可指定临时数据目录：

```bash
NM3U8DL_DATA_DIR=/tmp/nm3-app-test open "app/dist/拾流.app"
```

> 开源分发仍需 Developer ID 签名 + 公证；当前 ad-hoc 签名只保证本机可双击运行，
> 传给别人会触发 Gatekeeper 提示。脚本已预留 `codesign` 步骤，替换签名身份即可。

---

## 本机实测结果（v0.6.0 内核 / macOS 26.6 / arm64）

| 场景 | 结果 |
|---|---|
| 解析 HLS 多码率 | 22 条轨道正确归类（18 视频 / 3 音频 / 1 字幕） |
| 完整下载 + 混流 | `exit 0`，28.8MB mp4，收尾 `percent=100` |
| 只下视频（丢弃音轨/字幕） | 正常，`-da all -ds all` 生效 |
| 取消 | `state=canceled`，进度保留，临时分片保留 |
| 续传 | 中断后 `resume`，首帧进度 24.6%（取消时 22%），已有分片 mtime 未变 |
| 崩溃恢复 | `SIGKILL` 后重启，任务标为 `interrupted`，进度从临时目录重算（21.3%），续传后 100% |
| 前端 | 22 条轨道渲染、单选/复选、实时进度条、目录选择器、内核面板、代理设置面板均可用 |
| 代理分流 | `youtube.com` → socks5、`bilibili.com` → 直连、其他 → 系统代理，三条规则解析正确 |
| 代理真的生效 | 规则指向 `http://127.0.0.1:1`，任务失败且日志为 `Connection refused (127.0.0.1:1)` |
| 任务级覆盖 | 全局直连 + 任务覆盖为死代理 → 失败；覆盖为 `direct` → 成功（28.8MB） |
| 非法代理 | `ftp://` → `400 不支持的代理协议` |
| fd 上限 | `ulimit -S -n 256` 启动 → daemon 自动提到 8192（子进程继承） |
| 临时文件清理 | 保留临时文件的完成任务 10.8MB → 清理后释放 10.9MB，目录移除 |
| 删除任务 | 连 `jobs/<id>` 一起删（释放 10.7MB），产物 mp4 保留 |
| 队列 | 并发=1 提交 4 个 → 1 下载 + 3 排队（第 1/2/3 位） |
| 取消让位 | 取消运行中的任务 → 排队的立刻补位启动 |
| 并发调整 | 1 改成 3 → 队列里 2 个立即启动，无需重启 |
| 自动续传 | `SIGKILL` 后重启，4 个未完成任务全部自动续上并完成（各 145MB） |
| 假成功迁移 | 构造 `done` + 空 outputs 的记录 → 加载后变 `failed`、`canResume=true` |
| 换格式继续 | `POST resume {muxFormat:"mkv"}` → 命令行里 `format=mp4` 被替换为 `format=mkv`，仍只有一个 `-M` |
| 文件名带扩展名 | 输入 `测试片.mkv` → save-name `测试片`，命令行出现 `-M format=mkv` |
| 完成后清理 | `storage.cleanTmpOnDone=true` 时任务成功后自动删 `tmp`，失败保留 |
| ffmpeg 体检 | 命中内核目录的 x86_64 ffmpeg，`needsRosetta=true`，启动日志告警 |
| 鉴权 | 无 token `401`；伪造 Host `403`；带 token `200` |
| 目录浏览 | 越界路径 `400` |
| 进度来源 | 文件系统字节数（不依赖内核输出格式），700ms 刷新 |

---

## 界面结构

- 左侧导航：**新建任务（主按钮）/ 任务 / 设置**，底部显示内核版本。
  新建任务不再是独立页面，而是**弹窗**（780px，内容区滚动，底部吸附「开始下载」）。
- 任务页：每张卡片显示文件名、状态、线程/代理、进度、打开目录、停止/继续/日志。
- 新建任务弹窗：链接 → 解析 → **轨道（含选流表）** → **输出**（文件名/保存目录/混流/代理）→ 开始下载；
  提交成功后弹窗自动关闭并回到任务页。
- 设置页：左侧二级菜单，**下载 / 网络与代理 / 合并与工具 / 存储 / 内核**五个分区，
  右上角统一保存（未改动时按钮置灰）。例外：**下载源选择是"选完即存"**（它直接影响下次安装，
  不该还等一次手动保存），自定义地址在失焦时保存。

## 队列、并发与续传

- **续传**：任务中断/失败/取消后，点「继续」用原 argv 重跑；内核的 `<tmp>/<saveName>` 复用已落盘分片，
  只有中断瞬间正在写的 N 个分片（N=线程数）会重下。进度从原位置接着走。
- **自动续传**：设置里打开后，daemon 启动会把 `interrupted` 任务重新排队（默认关）。
- **并发**：任务先入队，并发上限（默认 2）内才启动；超出显示「排队第 N 位」。
  调整并发或取消任务会立刻把名额让给下一个。
- **线程**：单任务线程数默认 8（内核 `--thread-count`），总连接数 ≈ 并发 × 线程。

> 删除正在跑的任务会被拒绝（409），要先「停止」。

## 解析被 403 拦住怎么办

内核默认不是浏览器 UA，部分 CDN 会直接返回 403。界面上的处理：

1. 解析失败时错误里会直接写「站点可能要求 Referer/Cookie，或拒绝非浏览器 UA」；
2. 旁边给两个按钮：**用浏览器 UA 重试**（自动补 `-H "User-Agent: …"` 再解析一次）、
   **填写 Cookie / Referer**（展开请求头输入框，每行一条）；
3. 请求头输入框里也可以自己写 `User-Agent:` —— 写了就以你的为准，不会被覆盖；
4. 换了 UA / Cookie 还是 403，但同一条链接换个网络就能开，通常是**出口 IP 被绑定**：
   把链接卡下的「解析出口」切成「强制直连」再解析一次。有些站点同一批链接要求相反出口
   （这条走代理、那条走直连），这时不要用全局域名规则，用一次性覆盖。

> 判定是不是代理的问题：换一条已知可用的测试流在同一设置下解析。如果那条能过，
> 说明 403 来自站点侧（防盗链/UA/Cookie 或出口 IP 绑定），不是代理坏了。

## 混流失败与「假成功」

内核有时会**退出码 0 但什么都没产出**（混流失败、容器不收某轨道、跳过下载）。之前我们会把这种情况
误报成「已完成」，现在改为：

- 终态判定 = 退出码 0 **且**保存目录里有产物，否则判 `failed`；
- 失败时把内核最后几行原始输出（通常是 ffmpeg 报错）带进日志和 `error`；
- 历史里"done 但 outputs 为空"的记录自动迁移为 `failed`，可以「继续」。

**混流格式**可配（设置 → 系统与合并）：`mp4` / `mkv` / `none`。已失败的任务在卡片上可以直接点
「换 MKV 继续」——会复用已下载分片，只改 `-M format=` 这一个参数。

> 实测中遇到的具体例子：流里带 `Data, timed_id3` 轨时 mp4 容器拒收，混流失败但下载是完成的。

## ffmpeg 体检

启动日志和设置面板都会显示 ffmpeg 的路径与架构：

- 候选顺序：`{dataDir}/bin/ffmpeg` → `/opt/homebrew/bin/ffmpeg` → `/usr/local/bin/ffmpeg` → `/usr/bin/ffmpeg`；
  **不使用内核包自带的 ffmpeg**——官方包是 x86_64（走 Rosetta），而且那是内核发行包的附属文件，
  不是本应用的依赖，打包分发时无法假定它存在；
- **架构优先**：先选原生架构（`arm64`）的那个，没有原生版本才退回第一个存在的；内核官方包自带的
  常是 `x86_64`（走 Rosetta），因此被排在 Homebrew 之后；
- 架构不匹配会告警 `走 Rosetta，混流会明显变慢`；
- 设置 → 合并与工具 里会列出全部候选并标出架构、当前选中的那个（● 标记）；
- 想用自备静态版：放到 `<data-dir>/bin/ffmpeg`，它排第一。
- 没有 ffmpeg 或当前是 Rosetta 版时，设置页有按钮**一键安装**（`POST /api/system/ffmpeg/install`），
  **可切换下载源**（自动 / 官方 / 清华 / 阿里 / 腾讯 / 科大 / 华为 / 自定义地址），下载过程有百分比进度：
  从 PyPI 的 `imageio-ffmpeg` 平台 wheel 里取静态二进制，校验 sha256、验架构、冒烟跑一次再原子替换。
  国内直连优先走清华/阿里镜像（实测官方源 37KB/s、镜像 7 秒完成）；**同样遵循代理规则**。

> 本机现状：`<data-dir>/bin/ffmpeg` 已放**静态 arm64 ffmpeg 9.0**（50MB，只依赖系统框架，
> 带 libx264/libx265/aac/mov_text/libass）。daemon 自动优先选它，内核目录里那个 x86_64 只作兜底。
> 实测同一 80MB 文件重封装：arm64 0.29s vs x86_64 + Rosetta 0.54s（约 1.9 倍）。
>
> 为什么不是 `brew install ffmpeg`：本机环境禁止嵌套 `sandbox-exec`，brew 解包 bottle 时会报
> `sandbox_apply: Operation not permitted` 并整体中止（依赖与主包都未落地）。
> 换静态二进制反而更干净：无 dylib 依赖，可直接放进应用目录，也便于以后随应用分发。

## 临时文件与文件句柄

**临时文件位置**（macOS）：

```
~/Library/Application Support/com.nm3u8dl.desktop/
├── jobs/<jobId>/tmp/<saveName>/<taskDir>/NN.m4s.tmp   # 分片
└── probes/<probeId>/<saveName>/                       # 解析缓存
```

- 下载成功且开启「完成后删除临时文件」→ 内核自动清掉 `tmp/<saveName>`
- 取消 / 失败 / 中断 → 保留，续传要用
- 「移除」任务（终态）→ 连同整个 `jobs/<id>` 一起删，产物在保存目录不受影响
- 设置面板里能看到占用，并有「清理全部临时文件」：**所有任务的 tmp + 全部解析缓存**，
  跳过此刻正在运行的任务、正在解析的 probe，以及被运行中任务用作 workDir 的 probe 子树
  （它们的分片正在写，删了会让任务失败），跳过的数量会在提示里说明
- **下载日志不在清理范围内**：日志（最近 200 条）存在 `jobs/<id>/job.json` 里，清理只删 `tmp/` 与解析缓存，
  所以清完仍能翻看历史日志
- 日志要单独清：任务卡片展开日志后有「清空日志」，存储分区有「清理日志」（清全部任务）；
  两者都不影响任务记录、产物和续传

**`Too many open files`**：这是 `--ffmpeg-concat-mode PROTOCOL` 一次性打开全部分片导致的，
v0.6.0 默认已改用本机虚拟输入（`LOCAL_HTTP`），通常不再出现。仍遇到时按顺序试：

1. 设置面板把「目标上限」调到 8192+（daemon 启动时即提升，内核与 ffmpeg 继承，只升不降）
2. 「合并方式」改成 `concat 清单`（`--use-ffmpeg-concat-demuxer`，逐段读取）
3. 勾「纯二进制拼接」（`--binary-merge`，完全不调 ffmpeg；仅无加密 TS）

## 代理怎么用

界面上「代理设置」：

1. **兜底模式**：跟随系统代理（默认）/ 直连 / 自定义。仅对**未命中规则**的链接生效。
2. **域名规则**：从上到下先命中先用。`youtube.com` 命中自身与子域，`*.googlevideo.com` 只命中子域，
   代理一栏可写 `direct` / `system` / `http://127.0.0.1:7890` / `socks5://127.0.0.1:1080`。
3. **试一下**：贴一条链接，直接显示它会走哪个代理、命中哪条规则；
4. **一次性覆盖**：新建任务的链接卡下有「解析出口」（跟随规则 / 强制直连 / 强制系统代理 / 自定义地址），
   只影响这一次解析，不改设置也不加域名规则。解析成功后下载默认沿用同一个出口，
   避免「直连解析、代理下载」又 403；输出卡的「网络代理」仍可逐任务再改。
5. 下载前还能在选流卡片里**按任务覆盖**（跟随规则 / 强制直连 / 强制系统代理 / 具体代理地址）。

> 内核只支持整进程一个代理，没有按域名分流——分流是 daemon 在启动内核前算好，
> 因此探测与下载用的是同一个出口；代理选择会写进 `job.json`，续传不会因为改设置而换出口。

配置文件：`~/Library/Application Support/com.nm3u8dl.desktop/settings.json`（改完即时生效）。

## Tauri 原生外壳（P0 + P1 + P2）

除薄启动器 `.app` 外，还有一条 Tauri 2 原生窗口的分发路径：

```bash
./scripts/build-tauri.sh        # 产出 dist-tauri/拾流.app
```

外壳只做三件事：sidecar 拉起 daemon（显式 `--daemon` 抵消 bundle 路径的自动判定）、
等 `runtime.json` 就绪后把 WebView 导航到 `http://127.0.0.1:<port>/?token=...`、退出时回收子进程。
**前端与 HTTP 契约零改动**——WKWebView 拿到 token cookie 后，相对路径 fetch、`location.host`
的 WebSocket、HttpOnly 鉴权全部原样工作。两条壳共用同一数据目录，可来回切换。

已实现（P0）：原生窗口（无地址栏）、daemon 生命周期管理、单实例（第二次双击只唤回窗口）。
已实现（P1）：原生菜单栏（⌘N 新建 / ⌘, 设置）、系统托盘（左键唤回、右键菜单）、
点红色关闭按钮改为**隐藏**（下载继续，Dock 点击唤回），任务完成/失败/中断发 macOS 原生通知。
已实现（P2）：

- **原生目录选择**：壳内所有「选择目录」入口弹系统原生面板（结果直接回填输入框）；
  前端检测壳注入的 `window.__nm3Shell` 标记，浏览器/薄壳自动回退 HTTP 目录浏览。
- **托盘状态**：托盘 tooltip 实时显示「N 个任务下载中」。
- **Deep link**：`streamsnag://open?url=<m3u8链接>`（旧名 `nm3u8dl://` 兼容）唤回窗口并弹出预填好的新建任务弹窗。
  scheme 由打包配置注册；**ad-hoc 签名需要手动触发一次**：
  `open -a 拾流 "streamsnag://open?url=https://example.com/a.m3u8"`。
- **剪贴板预填**：打开新建任务弹窗时，若剪贴板是 m3u8/mpd 链接自动预填（只预填不建任务），
  读取失败可点「从剪贴板粘贴」按钮。
- **拖拽解析**：把本地 `.m3u8/.m3u/.mpd` 文件拖进窗口即自动解析出轨道
  （前端读文件内容交给 daemon 落盘解析，本地播放列表强制直连）。

自动更新（`tauri-plugin-updater`）仅有设计（见方案文档 P2.4 节），等对外分发时再实施。

## 下一步

1. 自动更新（tauri-plugin-updater，设计见 docs/Tauri外壳改造方案.md P2.4，等 Developer ID + 公证）。
2. 局域网模式：绑 `0.0.0.0` + 强制 token + 可选 TLS，手机上也能加任务。
3. DRM 流（`--key` / mp4decrypt）的 UI 与依赖管理。

> 已完成：内核/ffmpeg 下载进度、ffmpeg 体检与一键安装、首次引导、队列并发、
> `.app` 打包、Tauri 外壳 P0 + P1 + P2（原生目录选择、托盘状态、Deep link、
> 剪贴板预填、拖拽解析）。开机自启按需求不做。

---

## 已知取舍

- **进度靠文件系统统计**：跨内核版本稳，但拿不到每轨明细和精确 ETA；后续可加 L1 输出解析或自编译内核推 JSON 事件。
- **解析结果存在内存**：daemon 重启即失效，需要重新解析（任务记录不受影响）。
- **进度靠文件系统统计**：跨内核版本稳，但拿不到每轨明细和精确 ETA。
  分片没有 `Content-Length` 的流（很多 TS 源）分母是「已下分片平均体积 × 分片总数」估算值，
  百分比会随样本收敛，不是精确值。
- **不支持 DRM**：需要 `--key` 的场景未做 UI，内核会直接报解密失败。
- **仅 macOS**：用到了 PTY、`/dev/urandom`、`open` 命令等；Linux 上基本可用，Windows 需另做。
