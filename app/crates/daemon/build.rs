/// rust-embed 在编译期读取 web/dist；目录不存在会直接编译失败。
/// 这里兜底生成一个占位页，让「没跑过 npm build」的人也能编译成功并看到明确提示。
use std::path::Path;

fn main() {
    let dist = Path::new("../../web/dist");
    if !dist.exists() {
        let _ = std::fs::create_dir_all(dist);
    }
    if !dist.join("index.html").exists() {
        let _ = std::fs::write(
            dist.join("index.html"),
            "<!doctype html><meta charset=\"utf-8\"><title>未构建</title>\
             <body style=\"font:14px -apple-system;padding:40px\">\
             <h1>前端未构建</h1>\
             <p>请先执行：<code>cd web &amp;&amp; npm install &amp;&amp; npm run build</code>，然后重新编译。</p>",
        );
    }
    println!("cargo:rerun-if-changed=../../web/dist");
}
