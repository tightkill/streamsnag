use std::path::PathBuf;

fn main() {
    // 前端资源指纹：与 daemon 侧 api::asset_hash() 同算法（FNV-1a 64）。
    // 编译期对 ../../web/dist 的文件（相对路径 + 内容）求哈希，写入
    // NM3_ASSET_HASH 环境变量；运行期 shell 复用旧 daemon 前比对
    // /api/health 的 assetHash，不一致就重启 daemon 以加载新前端。
    // daemon 侧对 rust-embed 嵌入的同一批文件求哈希：嵌入相对路径以
    // web/dist 为根，所以这里也用相对路径并按字节内容求值，两边必然一致。
    let dist = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../web/dist");
    let hash = fnv_dir(&dist);
    println!("cargo:rustc-env=NM3_ASSET_HASH={hash}");
    println!("cargo:rerun-if-changed=../../web/dist");
    tauri_build::build()
}

/// 遍历目录（相对路径排序），对「路径字节 + 0xff 分隔 + 内容字节」做 FNV-1a。
fn fnv_dir(root: &PathBuf) -> String {
    const FNV_OFFSET: u64 = 0xcbf29ce484222325;
    const FNV_PRIME: u64 = 0x100000001b3;
    fn mix(mut hash: u64, bytes: &[u8]) -> u64 {
        for b in bytes {
            hash ^= *b as u64;
            hash = hash.wrapping_mul(FNV_PRIME);
        }
        hash
    }

    let mut files: Vec<PathBuf> = Vec::new();
    collect(&root, &mut files);
    files.sort();

    let mut hash = FNV_OFFSET;
    for f in &files {
        let Ok(rel) = f.strip_prefix(root) else { continue };
        let Ok(content) = std::fs::read(f) else { continue };
        hash = mix(hash, rel.to_string_lossy().as_bytes());
        hash ^= 0xff;
        hash = mix(hash, &content);
    }
    format!("{hash:016x}")
}

fn collect(dir: &std::path::Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}
