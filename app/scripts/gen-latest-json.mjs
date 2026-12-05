#!/usr/bin/env node
// 生成 tauri updater 的 latest.json（darwin-aarch64）。
//
// 用法（CI 里由 build.yml 调用）：
//   node app/scripts/gen-latest-json.mjs \
//     --artifact-dir app/target/aarch64-apple-darwin/release/bundle/macos \
//     --base-url https://github.com/<owner>/<repo>/releases/download/v0.2.0 \
//     --notes "本次更新说明" \
//     --out dist/latest.json
//
// 会在 artifact-dir 里找 *.app.tar.gz 与同名 .sig，输出：
// {
//   "version": "0.2.0",
//   "pub_date": "<ISO8601>",
//   "notes": "...",
//   "platforms": { "darwin-aarch64": { "signature": "<.sig 内容>", "url": "<tar.gz 直链>" } }
// }
import { readdirSync, readFileSync, writeFileSync, mkdirSync } from 'node:fs'
import { basename, dirname, join, resolve } from 'node:path'
import { argv, exit } from 'node:process'

function arg(name) {
  const i = argv.indexOf(`--${name}`)
  if (i === -1 || i + 1 >= argv.length) return null
  return argv[i + 1]
}

const artifactDir = arg('artifact-dir')
const baseUrl = arg('base-url')
const out = arg('out')
const notes = arg('notes') ?? ''
let version = arg('version')
const tag = arg('tag')

if (!artifactDir || !baseUrl || !out) {
  console.error('缺少参数：--artifact-dir / --base-url / --out 为必填')
  exit(1)
}
if (!version && tag) {
  version = tag.replace(/^v/, '')
}
if (!version) {
  console.error('缺少版本来源：--version 或 --tag')
  exit(1)
}

// 找 tauri 产出的 updater 产物：拾流.app.tar.gz + 拾流.app.tar.gz.sig
const files = readdirSync(resolve(artifactDir))
const tarball = files.find((f) => f.endsWith('.app.tar.gz'))
if (!tarball) {
  console.error(`在 ${artifactDir} 里找不到 *.app.tar.gz（确认构建时设置了签名私钥）`)
  exit(1)
}
const sigFile = tarball + '.sig'
let signature
try {
  signature = readFileSync(join(resolve(artifactDir), sigFile), 'utf8').trim()
} catch {
  console.error(`找不到签名文件 ${sigFile}（createUpdaterArtifacts 未生效？）`)
  exit(1)
}

// GitHub Release 资产名支持非 ASCII，但直链需要按 RFC 3986 编码
const url = `${baseUrl.replace(/\/$/, '')}/${encodeURIComponent(tarball)}`

const manifest = {
  version,
  pub_date: new Date().toISOString(),
  notes,
  platforms: {
    'darwin-aarch64': { signature, url },
  },
}

const outPath = resolve(out)
mkdirSync(dirname(outPath), { recursive: true })
writeFileSync(outPath, JSON.stringify(manifest, null, 2) + '\n')
console.log(`latest.json 已生成：${outPath}`)
console.log(`  version   : ${version}`)
console.log(`  asset     : ${basename(join(artifactDir, tarball))}`)
console.log(`  url       : ${url}`)
