use crate::kernel::{target_rid, version_of};
use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

pub const REPO: &str = "nilaoda/N_m3u8DL-RE";
const UA: &str = "nm3u8dl-desktop/0.1";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInfo {
    pub tag: String,
    pub asset_name: String,
    pub url: String,
    pub size: u64,
    pub digest: Option<String>,
    pub published_at: String,
    pub rid: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledKernel {
    pub version: String,
    pub path: String,
    pub size: u64,
    pub installed_at: Option<String>,
}

pub fn list_installed(kernels_dir: &Path) -> Vec<InstalledKernel> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(kernels_dir) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        // file_type() 不跟随软链：`current` 是软链，不能算作一个"已装版本"
        let Ok(ft) = entry.file_type() else { continue };
        if !ft.is_dir() || name.starts_with('.') {
            continue;
        }
        let bin = path.join("N_m3u8DL-RE");
        if !bin.exists() {
            continue;
        }
        let size = fs::metadata(&bin).map(|m| m.len()).unwrap_or(0);
        let installed_at = fs::read(path.join(".installed.json"))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Value>(&raw).ok())
            .and_then(|v| v.get("installedAt").and_then(|x| x.as_str()).map(String::from));
        out.push(InstalledKernel {
            version: name,
            path: path.display().to_string(),
            size,
            installed_at,
        });
    }
    out.sort_by(|a, b| a.version.cmp(&b.version));
    out
}

pub fn current_version(kernels_dir: &Path) -> Option<String> {
    let link = kernels_dir.join("current");
    fs::read_link(&link)
        .ok()
        .and_then(|p| p.file_name().map(|s| s.to_string_lossy().to_string()))
}

/// 查最新 release 里匹配本机架构的资产。
///
/// 走 `settings` 里的代理规则：GitHub 在很多网络下必须过代理才能通。
pub fn check_latest(settings: &crate::settings::Settings) -> Result<Option<ReleaseInfo>> {
    let rid = target_rid();
    let url = format!("https://api.github.com/repos/{REPO}/releases?per_page=10");
    let ep = crate::net::endpoint_for(&url, settings);
    tracing::info!("检查内核更新：出口 {}", ep.label);
    let resp = ep
        .agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
        .with_context(|| format!("请求 GitHub Release 失败（出口 {}）", ep.label))?;
    let body: Value = resp.into_json().context("Release 响应不是合法 JSON")?;
    let releases = body.as_array().context("Release 响应应为数组")?;

    for release in releases {
        if release.get("draft").and_then(|v| v.as_bool()) == Some(true) {
            continue;
        }
        let tag = release.get("tag_name").and_then(|v| v.as_str()).unwrap_or("");
        let published = release
            .get("published_at")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let Some(assets) = release.get("assets").and_then(|v| v.as_array()) else {
            continue;
        };
        for asset in assets {
            let name = asset.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if name.contains(rid) && name.ends_with(".tar.gz") {
                return Ok(Some(ReleaseInfo {
                    tag: tag.to_string(),
                    asset_name: name.to_string(),
                    url: asset
                        .get("browser_download_url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                    size: asset.get("size").and_then(|v| v.as_u64()).unwrap_or(0),
                    digest: asset
                        .get("digest")
                        .and_then(|v| v.as_str())
                        .map(String::from),
                    published_at: published.to_string(),
                    rid: rid.to_string(),
                }));
            }
        }
    }
    Ok(None)
}

/// 下载 → 校验 → 解压 → 冒烟测试 → 落盘为不可变版本目录 → 切换 current。
pub fn install(
    kernels_dir: &Path,
    rel: &ReleaseInfo,
    settings: &crate::settings::Settings,
    progress: &dyn Fn(&str, u64, u64),
) -> Result<String> {
    let staging = kernels_dir.join(format!(".staging-{}", uuid::Uuid::new_v4()));
    fs::create_dir_all(&staging)?;
    let pkg = staging.join("pkg.tar.gz");

    download(&rel.url, &pkg, settings, rel.size, progress)?;

    progress("verifying", 0, 0);
    if let Some(digest) = &rel.digest {
        verify_sha256(&pkg, digest)?;
    }

    progress("extracting", 0, 0);
    let bin = staging.join("N_m3u8DL-RE");
    extract_binary(&pkg, &bin).context("解压内核失败")?;
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755))?;
    let _ = fs::remove_file(&pkg);

    let version = version_of(&bin).ok_or_else(|| anyhow!("新内核 --version 未通过，已放弃安装"))?;
    let safe_version = version.replace('/', "_");
    let dest = kernels_dir.join(&safe_version);
    if dest.exists() {
        fs::remove_dir_all(&dest)?;
    }
    fs::write(
        staging.join(".installed.json"),
        serde_json::to_vec_pretty(&json!({
            "version": version,
            "asset": rel.asset_name,
            "digest": rel.digest,
            "installedAt": chrono_like_now(),
        }))?,
    )?;
    fs::rename(&staging, &dest)?;
    activate(kernels_dir, &safe_version)?;
    Ok(version)
}

pub fn activate(kernels_dir: &Path, version: &str) -> Result<()> {
    let target = kernels_dir.join(version);
    if !target.join("N_m3u8DL-RE").exists() {
        return Err(anyhow!("版本 {version} 不存在"));
    }
    let link = kernels_dir.join("current");
    let tmp = kernels_dir.join(".current.tmp");
    let _ = fs::remove_file(&tmp);
    std::os::unix::fs::symlink(&target, &tmp)?;
    // rename 覆盖软链接是原子的：要么旧的生效，要么新的生效，不会出现悬空
    fs::rename(&tmp, &link)?;
    Ok(())
}

fn download(
    url: &str,
    dest: &Path,
    settings: &crate::settings::Settings,
    expected_size: u64,
    progress: &dyn Fn(&str, u64, u64),
) -> Result<()> {
    // 资产实际落在 objects.githubusercontent.com，与 API 域名不同，
    // 所以这里重新解析一次出口 —— 规则可能只覆盖了其中一个域名。
    let ep = crate::net::endpoint_for(url, settings);
    tracing::info!("下载内核资产：出口 {}", ep.label);
    let resp = ep
        .agent
        .get(url)
        .call()
        .with_context(|| format!("下载失败: {url}（出口 {}）", ep.label))?;

    // 优先用 Content-Length，缺失时退回 release 元数据里的 size
    let total = resp
        .header("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(expected_size);

    let mut reader = resp.into_reader();
    let mut file = fs::File::create(dest)?;
    let mut buf = [0u8; 64 * 1024];
    let mut done = 0u64;
    let mut last = std::time::Instant::now();
    loop {
        let n = reader.read(&mut buf)?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n])?;
        done += n as u64;
        // 250ms 一次足够平滑，又不会把事件通道刷爆
        if last.elapsed() >= std::time::Duration::from_millis(250) {
            progress("downloading", done, total);
            last = std::time::Instant::now();
        }
    }
    file.flush()?;
    progress("downloading", done, total);
    Ok(())
}

fn verify_sha256(path: &Path, digest: &str) -> Result<()> {
    let expected = digest.trim_start_matches("sha256:").to_lowercase();
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let actual = format!("{:x}", hasher.finalize());
    if actual != expected {
        let _ = fs::remove_file(path);
        return Err(anyhow!("sha256 不匹配，已丢弃下载内容"));
    }
    Ok(())
}

fn extract_binary(pkg: &Path, dest: &Path) -> Result<()> {
    let file = fs::File::open(pkg)?;
    let gz = flate2::read::GzDecoder::new(file);
    let mut archive = tar::Archive::new(gz);
    for entry in archive.entries()? {
        let mut entry = entry?;
        let path: PathBuf = entry.path()?.to_path_buf();
        let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if fname == "N_m3u8DL-RE" {
            entry.unpack(dest)?;
            return Ok(());
        }
    }
    Err(anyhow!("压缩包内没有 N_m3u8DL-RE"))
}

fn chrono_like_now() -> String {
    // 不引时间库，用 epoch 秒，前端自己格式化
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    secs.to_string()
}
