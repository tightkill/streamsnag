pub mod args;
pub mod manager;
pub mod meta;
pub mod progress;
pub mod runner;

use std::path::Path;
use std::process::{Command, Stdio};

/// 读取内核版本指纹：`0.6.0+df70f0b3da0c630bd413bf617e758051f6b64757`。
pub fn version_of(bin: &Path) -> Option<String> {
    let out = Command::new(bin)
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let line = text.lines().next().unwrap_or("").trim().to_string();
    if line.is_empty() {
        None
    } else {
        Some(line)
    }
}

/// 当前机器的内核 RID，对应官方 release 资产命名。
pub fn target_rid() -> &'static str {
    if cfg!(target_arch = "aarch64") {
        "osx-arm64"
    } else {
        "osx-x64"
    }
}
