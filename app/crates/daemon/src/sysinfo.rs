use serde::Serialize;
use std::fs;
use std::path::Path;

/// 当前进程的文件描述符软/硬上限。
///
/// 这个值会被 spawn 出去的内核与 ffmpeg 继承，所以在这里提上去就等于对整条链路生效
/// （Windows 没有这套机制，本项目只做 macOS）。
#[derive(Debug, Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FdLimit {
    pub soft: u64,
    pub hard: u64,
}

pub fn fd_limit() -> FdLimit {
    unsafe {
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) != 0 {
            return FdLimit { soft: 0, hard: 0 };
        }
        FdLimit {
            soft: lim.rlim_cur as u64,
            hard: normalize(lim.rlim_max),
        }
    }
}

fn normalize(v: libc::rlim_t) -> u64 {
    if v == libc::RLIM_INFINITY {
        u64::MAX
    } else {
        v as u64
    }
}

/// 把软上限提到 target（不超过硬上限）。target=0 表示不干预。
/// 返回实际生效的软上限。
pub fn raise_nofile(target: u64) -> std::io::Result<u64> {
    if target == 0 {
        return Ok(fd_limit().soft);
    }
    unsafe {
        let mut lim = libc::rlimit {
            rlim_cur: 0,
            rlim_max: 0,
        };
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        let hard = normalize(lim.rlim_max);
        let want = if hard == u64::MAX {
            target
        } else {
            target.min(hard)
        };
        if (lim.rlim_cur as u64) >= want {
            return Ok(lim.rlim_cur as u64);
        }
        lim.rlim_cur = want as libc::rlim_t;
        if libc::setrlimit(libc::RLIMIT_NOFILE, &lim) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(want)
    }
}

/// 本机架构标识，与 `file -b` 的输出对齐（"arm64" / "x86_64"）。
pub fn host_arch() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    }
}

/// 二进制架构（用于发现"自带 ffmpeg 是 x86_64、跑在 Rosetta 上"这种坑）。
pub fn binary_arch(path: &Path) -> Option<String> {
    let out = std::process::Command::new("file")
        .arg("-b")
        .arg(path)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    if text.contains("arm64") {
        Some("arm64".to_string())
    } else if text.contains("x86_64") {
        Some("x86_64".to_string())
    } else {
        Some(text.trim().chars().take(60).collect())
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegCandidate {
    pub path: String,
    pub arch: Option<String>,
    pub exists: bool,
    /// 架构与本机一致（不需要 Rosetta）
    pub native: bool,
    /// 是否就是实际使用的那一个
    pub chosen: bool,
}

/// 所有候选 ffmpeg 及其架构 —— 界面用它解释「为什么用了这一个」。
pub fn ffmpeg_candidates(data_dir: &Path, kernel: Option<&Path>) -> Vec<FfmpegCandidate> {
    let chosen = crate::kernel::args::ffmpeg_bin(data_dir, kernel);
    crate::kernel::args::ffmpeg_candidate_paths(data_dir, kernel)
        .into_iter()
        .map(|p| {
            let exists = p.is_file();
            let arch = if exists { binary_arch(&p) } else { None };
            FfmpegCandidate {
                native: arch.as_deref() == Some(host_arch()),
                chosen: chosen.as_deref() == Some(p.as_path()),
                path: p.display().to_string(),
                arch,
                exists,
            }
        })
        .collect()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegInfo {
    pub path: Option<String>,
    pub arch: Option<String>,
    /// true 表示架构与本机不匹配，正在走 Rosetta（会明显变慢）
    pub needs_rosetta: bool,
    pub version: Option<String>,
}

pub fn ffmpeg_report(path: Option<&Path>) -> FfmpegInfo {
    let Some(path) = path else {
        return FfmpegInfo {
            path: None,
            arch: None,
            needs_rosetta: false,
            version: None,
        };
    };
    let arch = binary_arch(path);
    let needs_rosetta = host_arch() == "arm64" && arch.as_deref() == Some("x86_64");
    let version = std::process::Command::new(path)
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
        });
    FfmpegInfo {
        path: Some(path.display().to_string()),
        arch,
        needs_rosetta,
        version,
    }
}

/// 目录占用（递归）。
pub fn dir_bytes(dir: &Path) -> u64 {
    let mut total = 0u64;
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.metadata() {
            Ok(m) if m.is_dir() => total += dir_bytes(&path),
            Ok(m) => total += m.len(),
            _ => {}
        }
    }
    total
}

/// 递归删除目录（只用于本应用自己的 jobs/probes 目录）。
pub fn remove_dir(dir: &Path) -> u64 {
    let size = dir_bytes(dir);
    if dir.exists() {
        let _ = fs::remove_dir_all(dir);
    }
    size
}
