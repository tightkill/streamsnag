use crate::error::{ApiError, ApiResult};
use crate::settings::{FfmpegOptions, Settings};
use crate::state::AppState;
use crate::sysinfo;
use crate::transfer::{self, Poller};
use axum::extract::State;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::io::Read;
use std::path::Path;
use std::process::Command;

const PYPI_JSON: &str = "https://pypi.org/pypi/imageio-ffmpeg/json";
const SCOPE: &str = "ffmpeg";

/// 内置下载源。国内直连官方源经常只有几十 KB/s，所以列了几个可用镜像（实测均返回 206）。
/// `base` 为空表示"用 PyPI 元数据里给的原始地址"。
pub const BUILTIN_SOURCES: [(&str, &str, &str); 7] = [
    ("auto", "自动（代理优先官方，直连优先镜像）", ""),
    ("official", "官方 PyPI", ""),
    ("tsinghua", "清华镜像", "https://pypi.tuna.tsinghua.edu.cn"),
    ("aliyun", "阿里云镜像", "https://mirrors.aliyun.com/pypi"),
    ("tencent", "腾讯云镜像", "https://mirrors.cloud.tencent.com/pypi"),
    ("ustc", "中科大镜像", "https://mirrors.ustc.edu.cn/pypi"),
    (
        "huawei",
        "华为云镜像",
        "https://repo.huaweicloud.com/repository/pypi",
    ),
];

/// 给设置页用的源清单 + 当前选择。
pub async fn sources(State(st): State<AppState>) -> Json<Value> {
    let opts = st
        .settings
        .lock()
        .map(|s| s.ffmpeg.clone())
        .unwrap_or_default();
    let mut list: Vec<Value> = BUILTIN_SOURCES
        .iter()
        .map(|(id, label, base)| json!({ "id": id, "label": label, "base": base }))
        .collect();
    list.push(json!({ "id": "custom", "label": "自定义地址", "base": "" }));
    Json(json!({
        "sources": list,
        "current": { "source": opts.source, "customUrl": opts.custom_url },
        "hostArch": sysinfo::host_arch(),
    }))
}

#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct InstallReq {
    /// 本次覆盖使用的源 id；缺省取设置里的
    #[serde(default)]
    pub source: Option<String>,
    /// 源为 custom 时的地址（完整 wheel 地址，或镜像 base）
    #[serde(default)]
    pub url: Option<String>,
}

/// 一键安装 ffmpeg（静态、原生架构）。
///
/// 为什么用 PyPI 上的 imageio-ffmpeg 而不是"官网下载"：
/// macOS 没有 ffmpeg 官方二进制分发，常见第三方静态构建站实测都不可靠
/// （evermeet 明确不提供 arm64；osxexperts 限流 429/503；martin-riedl TLS 握手失败）。
/// imageio-ffmpeg 的平台 wheel 里带的正是 macOS 静态构建（arm64 / x86_64 各一版），
/// PyPI 有全球 CDN、且元数据直接给 sha256，校验链路不用自建信任体系。
pub async fn install(
    State(st): State<AppState>,
    body: Option<Json<InstallReq>>,
) -> ApiResult<Json<Value>> {
    let data_dir = st.cfg.data_dir.clone();
    let mut settings = st.settings.lock().map(|s| s.clone()).unwrap_or_default();
    if let Some(req) = body.as_ref() {
        if let Some(src) = req.0.source.clone() {
            settings.ffmpeg.source = src;
        }
        if let Some(url) = req.0.url.clone() {
            settings.ffmpeg.custom_url = url;
        }
    }

    transfer::stage(&st, SCOPE, "resolving", "正在获取版本信息…");
    let st2 = st.clone();
    let result = tokio::task::spawn_blocking(move || install_blocking(&data_dir, &settings, st2))
        .await
        .map_err(|e| ApiError::Internal(format!("安装线程异常: {e}")))?;

    match result {
        Ok(v) => {
            transfer::finish(&st, SCOPE, true, "ffmpeg 已就绪");
            tracing::info!("ffmpeg 安装完成: {}", v["path"]);
            Ok(Json(v))
        }
        Err(e) => {
            transfer::finish(&st, SCOPE, false, &format!("安装失败: {e}"));
            Err(ApiError::Upstream(format!("安装 ffmpeg 失败: {e}")))
        }
    }
}

fn install_blocking(data_dir: &Path, settings: &Settings, st: AppState) -> anyhow::Result<Value> {
    let host = sysinfo::host_arch();
    // wheel 名里的架构标记：arm64 / x86_64
    let want_arch = if host == "arm64" { "arm64" } else { "x86_64" };

    // 1) 取 PyPI 元数据，挑与本机架构匹配的 macOS wheel
    //    出口同样按代理规则解析：部分地区 PyPI 需要代理才能访问
    let meta_ep = crate::net::endpoint_for(PYPI_JSON, settings);
    tracing::info!("安装 ffmpeg：元数据出口 {}", meta_ep.label);
    let meta: Value = meta_ep
        .agent
        .get(PYPI_JSON)
        .call()
        .map_err(|e| anyhow::anyhow!("获取 PyPI 元数据失败（出口 {}）: {e}", meta_ep.label))?
        .into_json()
        .map_err(|e| anyhow::anyhow!("解析 PyPI 元数据失败: {e}"))?;

    let version = meta["info"]["version"]
        .as_str()
        .unwrap_or("unknown")
        .to_string();

    let files = meta["urls"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("PyPI 返回里没有文件列表"))?;

    let picked = files
        .iter()
        .find(|f| {
            let name = f["filename"].as_str().unwrap_or("");
            name.ends_with(".whl") && name.contains("macosx") && name.contains(want_arch)
        })
        .ok_or_else(|| {
            anyhow::anyhow!("PyPI 上没有适用于 macOS {want_arch} 的 wheel（当前版本 {version}）")
        })?;

    let official_url = picked["url"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("wheel 缺少下载地址"))?;
    let total = picked["size"].as_u64().unwrap_or(0);
    let expected_sha = picked["digests"]["sha256"]
        .as_str()
        .map(|s| s.to_lowercase());

    // 2) 下载 wheel：用 curl（支持 -x 走代理、慢速超时、失败换源）
    let tmp_dir = data_dir.join("tmp-install");
    std::fs::create_dir_all(&tmp_dir)?;
    let whl = tmp_dir.join("imageio-ffmpeg.whl");
    let _ = std::fs::remove_file(&whl);

    transfer::stage(&st, SCOPE, "downloading", "正在下载 ffmpeg…");
    let poller = Poller::start(st.clone(), SCOPE, whl.clone(), total);
    let downloaded = download_wheel(official_url, &whl, settings);
    drop(poller);
    let (used_url, dl_label) = downloaded?;
    tracing::info!("安装 ffmpeg：{used_url} 下载完成（出口 {dl_label}）");

    // 3) sha256 校验（PyPI 元数据里给的）
    transfer::stage(&st, SCOPE, "verifying", "正在校验完整性…");
    if let Some(expected) = expected_sha {
        let mut hasher = Sha256::new();
        let mut f = std::fs::File::open(&whl)?;
        let mut buf = [0u8; 64 * 1024];
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let got = format!("{:x}", hasher.finalize());
        if got != expected {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            anyhow::bail!("sha256 不匹配，已丢弃下载内容");
        }
    }

    // 4) 解包（wheel 就是 zip，用系统自带 unzip 少一个依赖）
    transfer::stage(&st, SCOPE, "extracting", "正在解包…");
    let extract_dir = tmp_dir.join("bin");
    std::fs::create_dir_all(&extract_dir)?;
    let status = Command::new("/usr/bin/unzip")
        .arg("-o")
        .arg("-j")
        .arg(&whl)
        .arg("imageio_ffmpeg/binaries/*")
        .arg("-d")
        .arg(&extract_dir)
        .status()
        .map_err(|e| anyhow::anyhow!("调用 unzip 失败: {e}"))?;
    if !status.success() {
        anyhow::bail!("解包 wheel 失败（unzip 退出码 {status}）");
    }

    let bin = std::fs::read_dir(&extract_dir)?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.starts_with("ffmpeg-"))
                .unwrap_or(false)
        })
        .ok_or_else(|| anyhow::anyhow!("wheel 里没有找到 ffmpeg 可执行文件"))?;

    // 5) 架构必须与本机一致，否则装了也白装
    let arch = sysinfo::binary_arch(&bin);
    if arch.as_deref() != Some(host) {
        anyhow::bail!(
            "下载到的二进制架构是 {}，与本机 {host} 不一致",
            arch.unwrap_or_else(|| "未知".into())
        );
    }

    // 6) 先冒烟跑一次，坏文件不留到线上
    let version_text = Command::new(&bin)
        .arg("-version")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(80)
                .collect::<String>()
        })
        .ok_or_else(|| anyhow::anyhow!("下载到的 ffmpeg 无法运行（可能是架构或签名问题）"))?;

    // 7) 原子替换到 <data-dir>/bin/ffmpeg
    let target_dir = data_dir.join("bin");
    std::fs::create_dir_all(&target_dir)?;
    let target = target_dir.join("ffmpeg");
    let staging = target_dir.join("ffmpeg.new");
    std::fs::copy(&bin, &staging)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755))?;
    }
    let replaced = target.exists();
    std::fs::rename(&staging, &target)?;

    let _ = std::fs::remove_dir_all(&tmp_dir);

    Ok(json!({
        "ok": true,
        "path": target.display().to_string(),
        "arch": arch,
        "version": version_text,
        "sizeBytes": std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0),
        "source": format!("pypi/imageio-ffmpeg {version}"),
        "proxy": dl_label,
        "downloadedFrom": used_url,
        "replaced": replaced,
    }))
}

/// 按「设置的源」生成候选下载地址，依次尝试；任何来源都要过 sha256。
fn download_wheel(
    official: &str,
    dest: &Path,
    settings: &Settings,
) -> anyhow::Result<(String, String)> {
    let (proxy, label) = crate::net::proxy_url_for(official, settings);
    let candidates = candidate_urls(official, &settings.ffmpeg, proxy.is_some());

    let mut last_err = String::new();
    for src in candidates {
        match curl_get(&src, dest, proxy.as_deref()) {
            Ok(()) => {
                let size = std::fs::metadata(dest).map(|m| m.len()).unwrap_or(0);
                if size > 1_000_000 {
                    return Ok((src, label));
                }
                last_err = format!("{src} 返回内容过小（{size} 字节）");
            }
            Err(e) => last_err = format!("{src}: {e}"),
        }
    }
    anyhow::bail!("所有下载源都失败，最后一次：{last_err}")
}

/// 候选顺序：
/// - 指定了具体源 → 该源优先，其余镜像兜底；
/// - `auto` → 有代理时官方优先（代理通常能直连国外），直连时镜像优先；
/// - `custom` → 用户地址优先，其余兜底。
fn candidate_urls(official: &str, opts: &FfmpegOptions, has_proxy: bool) -> Vec<String> {
    let path = official.find("/packages/").map(|i| &official[i..]);
    let mut out: Vec<String> = Vec::new();

    let mut push = |u: String| {
        if !out.contains(&u) {
            out.push(u);
        }
    };

    let custom = opts.custom_url.trim();
    if opts.source == "custom" && !custom.is_empty() {
        // 允许填完整 wheel 地址，也允许只填镜像 base（缺 /packages/ 路径时补上）
        if custom.contains("/packages/") {
            push(custom.to_string());
        } else if let Some(p) = path {
            push(format!("{}{p}", custom.trim_end_matches('/')));
        }
    }

    let base_of = |id: &str| -> Option<&str> {
        BUILTIN_SOURCES
            .iter()
            .find(|(sid, _, _)| *sid == id)
            .map(|(_, _, base)| *base)
    };

    let official_first = opts.source == "official" || (opts.source == "auto" && has_proxy);
    if official_first {
        push(official.to_string());
    }

    let order: Vec<&str> = match opts.source.as_str() {
        "tsinghua" => vec!["tsinghua", "aliyun", "tencent", "ustc", "huawei"],
        "aliyun" => vec!["aliyun", "tsinghua", "tencent", "ustc", "huawei"],
        "tencent" => vec!["tencent", "tsinghua", "aliyun", "ustc", "huawei"],
        "ustc" => vec!["ustc", "tsinghua", "aliyun", "tencent", "huawei"],
        "huawei" => vec!["huawei", "tsinghua", "aliyun", "tencent", "ustc"],
        _ => vec!["tsinghua", "aliyun", "tencent", "ustc", "huawei"],
    };
    if let Some(p) = path {
        for id in order {
            if let Some(base) = base_of(id) {
                if !base.is_empty() {
                    push(format!("{base}{p}"));
                }
            }
        }
    }

    // 官方源永远兜底（`auto` 且有代理时已经排在最前）
    push(official.to_string());
    out
}

/// curl 下载：慢于 30KB/s 持续 20 秒就放弃，换下一个源。
fn curl_get(url: &str, dest: &Path, proxy: Option<&str>) -> anyhow::Result<()> {
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.args([
        "-sS",
        "-L",
        "--fail",
        "--connect-timeout",
        "15",
        "--max-time",
        "900",
        "--speed-limit",
        "30000",
        "--speed-time",
        "20",
        "-o",
    ])
    .arg(dest)
    .arg(url);

    if let Some(p) = proxy {
        // socks5 用 socks5h：让代理侧解析 DNS，避免本地解析失败
        let p = if p.starts_with("socks5://") {
            p.replacen("socks5://", "socks5h://", 1)
        } else {
            p.to_string()
        };
        cmd.arg("-x").arg(p);
    }

    let out = cmd
        .output()
        .map_err(|e| anyhow::anyhow!("启动 curl 失败: {e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        anyhow::bail!("{}", msg.trim().chars().take(200).collect::<String>());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mirrors_keep_packages_path() {
        let official = "https://files.pythonhosted.org/packages/ab/cd/x.whl";
        let opts = FfmpegOptions {
            source: "tsinghua".into(),
            custom_url: String::new(),
        };
        let urls = candidate_urls(official, &opts, false);
        assert_eq!(
            urls.first().map(String::as_str),
            Some("https://pypi.tuna.tsinghua.edu.cn/packages/ab/cd/x.whl")
        );
        assert_eq!(urls.last().map(String::as_str), Some(official));
    }

    #[test]
    fn auto_with_proxy_prefers_official() {
        let official = "https://files.pythonhosted.org/packages/ab/cd/x.whl";
        let opts = FfmpegOptions {
            source: "auto".into(),
            custom_url: String::new(),
        };
        let urls = candidate_urls(official, &opts, true);
        assert_eq!(urls.first().map(String::as_str), Some(official));
    }

    #[test]
    fn custom_base_gets_path_appended() {
        let official = "https://files.pythonhosted.org/packages/ab/cd/x.whl";
        let opts = FfmpegOptions {
            source: "custom".into(),
            custom_url: "https://my.mirror/pypi/".into(),
        };
        let urls = candidate_urls(official, &opts, false);
        assert_eq!(
            urls.first().map(String::as_str),
            Some("https://my.mirror/pypi/packages/ab/cd/x.whl")
        );
    }
}
