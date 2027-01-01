#!/usr/bin/env python3
"""真实 BT 本地 swarm 端到端测试。

拓扑：
  临时 HTTP tracker（本脚本内置） ← seeder(aria2c) / leecher(拾流 daemon 内置 aria2)
  本地完整文件 + .torrent → seeder aria2c 校验后做种
  拾流 daemon 通过 magnet 链接（含 tr= 本地 tracker）下载：
    - 走 /api/inspect 识别 magnet
    - /api/jobs 创建任务，验证 元数据阶段 → followedBy → 下载完成
    - 单文件用例包含 暂停/继续 与 重复任务 409
    - 多文件用例验证多产物收集
    - .torrent 导入用例验证 /api/torrents/inspect 与 aria2.addTorrent

用法：
  python3 app/scripts/test-bt-swarm.py \
      [--daemon-bin app/target/debug/nm3u8dl-daemon] [--aria2c /opt/homebrew/bin/aria2c] \
      [--keep]

依赖：Python 3.9+ 标准库；真实 aria2c（PATH / Homebrew 自动查找）；已编译的 daemon 二进制。
"""

import argparse
import base64
import hashlib
import json
import os
import random
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path


def log(msg):
    print(msg, flush=True)


def fail(msg):
    print(f"FAIL: {msg}", flush=True)
    raise SystemExit(1)


# --------------------------------------------------------------------------- bencode


def bencode(value):
    if isinstance(value, bool):
        raise TypeError("bool not supported")
    if isinstance(value, int):
        return b"i%de" % value
    if isinstance(value, str):
        value = value.encode("utf-8")
    if isinstance(value, (bytes, bytearray)):
        value = bytes(value)
        return b"%d:%s" % (len(value), value)
    if isinstance(value, list):
        return b"l" + b"".join(bencode(v) for v in value) + b"e"
    if isinstance(value, dict):
        out = [b"d"]
        keys = sorted(value.keys(), key=lambda k: k.encode("utf-8") if isinstance(k, str) else bytes(k))
        for key in keys:
            out.append(bencode(key))
            out.append(bencode(value[key]))
        out.append(b"e")
        return b"".join(out)
    raise TypeError(f"unsupported bencode type: {type(value)!r}")


# --------------------------------------------------------------------------- tracker


class Tracker:
    """极简 BitTorrent HTTP tracker，只为本地测试提供 peer 交换。"""

    def __init__(self):
        self.lock = threading.Lock()
        self.peers = {}  # info_hash(bytes) -> {peer_id: (ip, port, left, at)}
        self.server = None
        self.port = None

    def start(self):
        tracker = self

        class Handler(BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, fmt, *args):  # noqa: A002 - silence
                pass

            def do_GET(self):  # noqa: N802
                parsed = urllib.parse.urlsplit(self.path)
                if not parsed.path.startswith("/announce"):
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()
                    return
                params = {}
                for part in parsed.query.split("&"):
                    if "=" in part:
                        key, value = part.split("=", 1)
                        params[urllib.parse.unquote(key)] = value
                info_hash = urllib.parse.unquote_to_bytes(params.get("info_hash", ""))
                peer_id = urllib.parse.unquote_to_bytes(params.get("peer_id", b"?"))
                try:
                    port = int(params.get("port", "0") or 0)
                    left = int(params.get("left", "0") or 0)
                except ValueError:
                    port, left = 0, 0
                event = params.get("event", "")
                ip = self.client_address[0]
                with tracker.lock:
                    table = tracker.peers.setdefault(info_hash, {})
                    if event == "stopped":
                        table.pop(peer_id, None)
                    else:
                        table[peer_id] = (ip, port, left, time.time())
                    others = [v for k, v in table.items() if k != peer_id and v[1] > 0]
                compact = b"".join(
                    socket.inet_aton(peer_ip) + struct.pack(">H", peer_port)
                    for peer_ip, peer_port, _, _ in others
                )
                complete = sum(1 for _, _, pleft, _ in others if pleft == 0)
                incomplete = len(others) - complete
                body = (
                    b"d8:completei" + str(complete).encode() + b"e"
                    b"10:incompletei" + str(incomplete).encode() + b"e"
                    b"8:intervali2e"
                    b"5:peers" + b"%d:%s" % (len(compact), compact) + b"e"
                )
                self.send_response(200)
                self.send_header("Content-Type", "text/plain")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                self.wfile.write(body)

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self.server.server_address[1]
        threading.Thread(target=self.server.serve_forever, daemon=True).start()
        return self.port

    def wait_for_seeder(self, info_hash_bytes, timeout=20.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            with self.lock:
                table = self.peers.get(info_hash_bytes, {})
                if any(entry[2] == 0 for entry in table.values()):
                    return True
            time.sleep(0.1)
        return False

    def stop(self):
        if self.server:
            try:
                self.server.shutdown()
                self.server.server_close()
            except Exception:
                pass


# --------------------------------------------------------------------------- torrents


def write_single_torrent(base: Path, announce: str):
    name = "bt-single.bin"
    size = 1_500_000
    piece_length = 32_768
    data = random.Random(42).randbytes(size)
    seed_dir = base / "seed-single"
    seed_dir.mkdir(parents=True)
    (seed_dir / name).write_bytes(data)
    pieces = b"".join(
        hashlib.sha1(data[i : i + piece_length]).digest()
        for i in range(0, size, piece_length)
    )
    info = {b"length": size, b"name": name, b"piece length": piece_length, b"pieces": pieces}
    torrent_bytes = bencode({b"announce": announce, b"info": info})
    info_hash = hashlib.sha1(bencode(info)).hexdigest().upper()
    expected = {name: data}
    return seed_dir, torrent_bytes, info_hash, name, expected, size


def write_multi_torrent(base: Path, announce: str, name="bt-multi", seed_a=7, seed_b=9):
    piece_length = 16_384
    payloads = {
        "a.bin": random.Random(seed_a).randbytes(180_000),
        "sub/b.bin": random.Random(seed_b).randbytes(90_000),
    }
    seed_dir = base / "seed-multi"
    root = seed_dir / name
    files = []
    concatenated = b""
    expected = {}
    for rel in ["a.bin", "sub/b.bin"]:
        data = payloads[rel]
        target = root / rel
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(data)
        concatenated += data
        files.append({b"length": len(data), b"path": [p.encode() for p in rel.split("/")]})
        expected[f"{name}/{rel}"] = data
    pieces = b"".join(
        hashlib.sha1(concatenated[i : i + piece_length]).digest()
        for i in range(0, len(concatenated), piece_length)
    )
    info = {
        b"files": files,
        b"name": name.encode(),
        b"piece length": piece_length,
        b"pieces": pieces,
    }
    torrent_bytes = bencode({b"announce": announce, b"info": info})
    info_hash = hashlib.sha1(bencode(info)).hexdigest().upper()
    return seed_dir, torrent_bytes, info_hash, name, expected, sum(len(v) for v in payloads.values())


# --------------------------------------------------------------------------- processes


def free_port():
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return port


def start_seeder(aria2c, seed_dir: Path, torrent_bytes: bytes, torrent_path: Path, upload_limit=None):
    torrent_path.write_bytes(torrent_bytes)
    port = free_port()
    cmd = [
        aria2c,
        "--no-conf=true",
        f"--dir={seed_dir}",
        f"--listen-port={port}",
        "--enable-dht=false",
        "--enable-dht6=false",
        "--enable-peer-exchange=false",
        "--bt-enable-lpd=false",
        "--seed-ratio=0",
        "--seed-time=10",
        "--check-integrity=true",
        "--file-allocation=none",
        "--summary-interval=0",
        "--console-log-level=warn",
    ]
    if upload_limit:
        cmd.append(f"--max-overall-upload-limit={upload_limit}")
    cmd.append(str(torrent_path))
    proc = subprocess.Popen(
        cmd,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    return proc, port


class Daemon:
    def __init__(self, binary: Path, workdir: Path):
        self.binary = binary
        self.workdir = workdir
        self.proc = None
        self.port = None
        self.token = None
        self.log_path = workdir / "daemon.log"

    def start(self):
        data_dir = self.workdir / "data"
        data_dir.mkdir(parents=True, exist_ok=True)
        env = dict(os.environ, NM3U8DL_DATA_DIR=str(data_dir))
        self.log_file = open(self.log_path, "wb")
        self.proc = subprocess.Popen(
            [str(self.binary), "--port", "0", "--no-open"],
            env=env,
            stdout=self.log_file,
            stderr=subprocess.STDOUT,
        )
        runtime = data_dir / "runtime.json"
        deadline = time.time() + 15
        while time.time() < deadline:
            if self.proc.poll() is not None:
                fail(f"daemon 提前退出（code {self.proc.returncode}），日志：{self.log_path}")
            if runtime.is_file():
                try:
                    info = json.loads(runtime.read_text())
                    if info.get("port"):
                        self.port = int(info["port"])
                        self.token = info.get("token")
                        if self.token:
                            break
                except Exception:
                    pass
            time.sleep(0.1)
        if not self.port or not self.token:
            fail(f"等待 daemon runtime.json 超时，日志：{self.log_path}")
        self.data_dir = data_dir

    def api(self, method: str, path: str, body=None, timeout=15):
        data = None
        headers = {"X-Token": self.token}
        if body is not None:
            data = json.dumps(body).encode()
            headers["Content-Type"] = "application/json"
        req = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}", data=data, headers=headers, method=method
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                raw = resp.read()
                return resp.status, json.loads(raw) if raw else {}
        except urllib.error.HTTPError as err:
            raw = err.read()
            try:
                payload = json.loads(raw) if raw else {}
            except Exception:
                payload = {"raw": raw.decode(errors="replace")}
            return err.code, payload

    def api_ok(self, method: str, path: str, body=None):
        status, payload = self.api(method, path, body)
        if status >= 400:
            fail(f"daemon API {method} {path} 返回 {status}: {payload}")
        return payload

    def wait_job(self, job_id: str, predicate, timeout: float, what: str):
        deadline = time.time() + timeout
        last = None
        while time.time() < deadline:
            last = self.api_ok("GET", f"/api/jobs/{job_id}")
            if predicate(last):
                return last
            if last.get("state") == "failed":
                fail(f"等待 {what} 失败：{last.get('error')}\n日志：{last.get('logs')}")
            time.sleep(0.25)
        fail(f"等待 {what} 超时；最后状态：{json.dumps(last, ensure_ascii=False)[:500]}")
        return last

    def stop(self):
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGTERM)
            try:
                self.proc.wait(timeout=8)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=3)
        try:
            self.log_file.close()
        except Exception:
            pass


def stop_proc(proc):
    if proc and proc.poll() is None:
        proc.terminate()
        try:
            proc.wait(timeout=4)
        except subprocess.TimeoutExpired:
            proc.kill()
            proc.wait(timeout=2)


def find_binary(explicit, env_name, candidates, label):
    if explicit:
        path = Path(explicit).expanduser()
        if path.is_file():
            return str(path)
        fail(f"{label} 不存在：{path}")
    env_value = os.environ.get(env_name)
    if env_value and Path(env_value).is_file():
        return env_value
    for candidate in candidates:
        if candidate and Path(candidate).is_file():
            return str(candidate)
    from shutil import which

    found = which(label)
    if found:
        return found
    fail(f"找不到 {label}，请用参数指定")


def discover_daemon(explicit):
    if explicit:
        path = Path(explicit).expanduser()
        if path.is_file():
            return str(path)
        fail(f"daemon 二进制不存在：{path}")
    repo = Path(__file__).resolve().parents[1]
    candidates = [
        repo / "target" / "debug" / "nm3u8dl-daemon",
        repo / "target" / "release" / "nm3u8dl-daemon",
    ]
    existing = [p for p in candidates if p.is_file()]
    if existing:
        # 选最近修改的
        existing.sort(key=lambda p: p.stat().st_mtime, reverse=True)
        return str(existing[0])
    fail("找不到 daemon 二进制，请先 `cargo build -p nm3u8dl-daemon` 或用 --daemon-bin 指定")


def verify_outputs(job, save_dir: Path, expected: dict, label: str):
    outputs = set(job.get("outputs") or [])
    expected_paths = {str(save_dir / rel) for rel in expected}
    if outputs != expected_paths:
        fail(f"{label} 产物列表不符：期望 {sorted(expected_paths)}，实际 {sorted(outputs)}")
    for rel, data in expected.items():
        path = save_dir / rel
        if not path.is_file():
            fail(f"{label} 缺少产物文件：{path}")
        actual = path.read_bytes()
        if actual != data:
            fail(f"{label} 产物内容不一致：{path}（{len(actual)} vs {len(data)} 字节）")
    log(f"  PASS 产物一致：{len(expected)} 个文件，共 {sum(len(v) for v in expected.values())} 字节")


def job_logs_text(job):
    return "\n".join(line.get("text", "") for line in job.get("logs") or [])


def run_case(daemon: Daemon, tracker: Tracker, aria2c: str, workdir: Path, case: str):
    log(f"== 用例：{case} ==")
    announce = f"http://127.0.0.1:{tracker.port}/announce"
    if case == "single":
        seed_dir, torrent_bytes, info_hash, name, expected, total = write_single_torrent(workdir, announce)
        upload_limit = "200K"
        test_pause = True
    else:
        seed_dir, torrent_bytes, info_hash, name, expected, total = write_multi_torrent(workdir, announce)
        upload_limit = None
        test_pause = False

    torrent_path = workdir / f"{case}.torrent"
    seeder, _seed_port = start_seeder(aria2c, seed_dir, torrent_bytes, torrent_path, upload_limit)
    try:
        info_hash_bytes = bytes.fromhex(info_hash)
        if not tracker.wait_for_seeder(info_hash_bytes, timeout=20):
            # 打印 seeder 输出辅助排查
            stop_proc(seeder)
            out = seeder.stdout.read() if seeder.stdout else ""
            fail(f"seeder 未在 tracker 上完成 announce（left=0）：{out[-800:]}")
        log(f"  seeder 就绪：info_hash={info_hash} name={name}")

        magnet = (
            f"magnet:?xt=urn:btih:{info_hash}"
            f"&dn={urllib.parse.quote(name)}"
            f"&tr={urllib.parse.quote(announce, safe='')}"
        )
        inspected = daemon.api_ok("POST", "/api/inspect", {"url": magnet})
        if inspected.get("kind") != "magnet":
            fail(f"inspect 未识别为 magnet：{inspected}")
        if inspected.get("infoHash") != info_hash:
            fail(f"inspect infoHash 不符：{inspected.get('infoHash')} != {info_hash}")
        if inspected.get("engineReady") is not True:
            fail(f"aria2 引擎未就绪：{inspected}")
        log("  PASS inspect 识别 magnet")

        save_dir = workdir / f"out-{case}"
        save_dir.mkdir(parents=True, exist_ok=True)
        created = daemon.api_ok(
            "POST",
            "/api/jobs",
            {"kind": "magnet", "url": magnet, "saveDir": str(save_dir)},
        )
        job_id = created["jobId"]

        # 重复任务应 409
        status, payload = daemon.api("POST", "/api/jobs", {"kind": "magnet", "url": magnet, "saveDir": str(save_dir)})
        if status != 409:
            fail(f"重复磁力任务应返回 409，实际 {status}: {payload}")
        log("  PASS 重复磁力任务返回 409")

        if test_pause:
            # 等元数据切换完成、真正开始传输后再暂停（totalBytes 变成种子总大小且已下载一部分）
            job = daemon.wait_job(
                job_id,
                lambda j: j["state"] == "downloading"
                and j["totalBytes"] == total
                and j["bytes"] > 100_000,
                25,
                "开始传输",
            )
            canceled = daemon.api_ok("POST", f"/api/jobs/{job_id}/cancel")
            assert canceled.get("ok") is True
            paused = daemon.wait_job(job_id, lambda j: j["state"] == "canceled", 15, "暂停完成")
            if not paused.get("canResume"):
                fail(f"暂停后 canResume 应为 true：{paused}")
            log(f"  PASS 暂停（已下载 {paused['bytes']} / {paused['totalBytes']} 字节）")
            time.sleep(0.6)
            daemon.api_ok("POST", f"/api/jobs/{job_id}/resume", {})
            job = daemon.wait_job(job_id, lambda j: j["state"] == "done", 60, "继续下载完成")
        else:
            job = daemon.wait_job(job_id, lambda j: j["state"] == "done", 40, "下载完成")

        logs = job_logs_text(job)
        if "已获取磁力元数据" not in logs:
            fail(f"任务日志中没有元数据 followedBy 切换记录：\n{logs}")
        log("  PASS 磁力元数据阶段切换（followedBy）")

        if job.get("bytes") != total or job.get("totalBytes") != total:
            fail(f"任务字节数不符：bytes={job.get('bytes')} total={job.get('totalBytes')} 期望={total}")
        if job.get("percent") != 100.0:
            fail(f"任务 percent 应为 100：{job.get('percent')}")
        verify_outputs(job, save_dir, expected, case)
        log(f"  PASS {case} 用例完成（{total} 字节）")
    finally:
        stop_proc(seeder)


def run_torrent_case(daemon: Daemon, tracker: Tracker, aria2c: str, workdir: Path):
    """本地 .torrent 导入：inspect 解析 + /api/jobs 提交 base64 种子，aria2.addTorrent 下载。"""
    log("== 用例：torrent-import ==")
    announce = f"http://127.0.0.1:{tracker.port}/announce"
    seed_dir, torrent_bytes, info_hash, name, expected, total = write_multi_torrent(
        workdir, announce, name="bt-import", seed_a=17, seed_b=19
    )
    torrent_path = workdir / "import.torrent"
    seeder, _seed_port = start_seeder(aria2c, seed_dir, torrent_bytes, torrent_path)
    try:
        if not tracker.wait_for_seeder(bytes.fromhex(info_hash), timeout=20):
            stop_proc(seeder)
            out = seeder.stdout.read() if seeder.stdout else ""
            fail(f"seeder 未就绪：{out[-800:]}")
        b64 = base64.b64encode(torrent_bytes).decode()
        inspected = daemon.api_ok(
            "POST",
            "/api/torrents/inspect",
            {"fileName": "import.torrent", "contentBase64": b64},
        )
        if inspected.get("kind") != "torrent":
            fail(f"inspect 未识别为 torrent：{inspected}")
        if inspected.get("infoHash") != info_hash:
            fail(f"种子 infoHash 不符：{inspected.get('infoHash')} != {info_hash}")
        if inspected.get("saveName") != name or inspected.get("totalBytes") != total:
            fail(f"种子元数据不符：{inspected}")
        if inspected.get("fileCount") != len(expected) or len(inspected.get("files") or []) != len(expected):
            fail(f"种子文件清单不符：{inspected}")
        if inspected.get("engineReady") is not True:
            fail(f"aria2 引擎未就绪：{inspected}")
        log(f"  PASS 种子解析：{name}（{inspected.get('fileCount')} 个文件，{total} 字节）")

        save_dir = workdir / "out-torrent"
        save_dir.mkdir(parents=True, exist_ok=True)
        created = daemon.api_ok(
            "POST",
            "/api/jobs",
            {
                "kind": "magnet",
                "url": "",
                "torrentBase64": b64,
                "torrentName": "import.torrent",
                "saveDir": str(save_dir),
            },
        )
        job_id = created["jobId"]
        status, payload = daemon.api(
            "POST",
            "/api/jobs",
            {
                "kind": "magnet",
                "url": "",
                "torrentBase64": b64,
                "saveDir": str(save_dir),
            },
        )
        if status != 409:
            fail(f"重复种子任务应返回 409，实际 {status}: {payload}")
        log("  PASS 重复种子任务返回 409")

        job = daemon.wait_job(job_id, lambda j: j["state"] == "done", 40, "种子任务下载完成")
        if job.get("bytes") != total or job.get("totalBytes") != total or job.get("percent") != 100.0:
            fail(f"种子任务进度字段不符：{job}")
        if (job.get("kind"), job.get("engine")) != ("magnet", "aria2"):
            fail(f"种子任务类型/引擎不符：kind={job.get('kind')} engine={job.get('engine')}")
        if "导入种子" not in job_logs_text(job):
            fail(f"种子任务日志缺少导入记录：{job_logs_text(job)}")
        verify_outputs(job, save_dir, expected, "torrent-import")
        log(f"  PASS torrent-import 用例完成（{total} 字节）")
    finally:
        stop_proc(seeder)


def main():
    parser = argparse.ArgumentParser(description="拾流 本地 BT swarm 端到端测试")
    parser.add_argument("--daemon-bin", help="nm3u8dl-daemon 二进制路径")
    parser.add_argument("--aria2c", help="aria2c 二进制路径")
    parser.add_argument("--keep", action="store_true", help="保留临时目录便于排查")
    args = parser.parse_args()

    daemon_bin = discover_daemon(args.daemon_bin)
    aria2c = find_binary(
        args.aria2c,
        "NM3_ARIA2",
        ["/opt/homebrew/bin/aria2c", "/usr/local/bin/aria2c"],
        "aria2c",
    )
    log(f"daemon: {daemon_bin}")
    log(f"aria2c: {aria2c}")

    workdir = Path(tempfile.mkdtemp(prefix="streamsnag-bt-swarm-"))
    tracker = Tracker()
    daemon = Daemon(Path(daemon_bin), workdir)
    try:
        tracker_port = tracker.start()
        log(f"本地 tracker: http://127.0.0.1:{tracker_port}/announce")
        daemon.start()
        log(f"daemon: http://127.0.0.1:{daemon.port}（数据目录 {daemon.data_dir}）")
        run_case(daemon, tracker, aria2c, workdir, "single")
        run_case(daemon, tracker, aria2c, workdir, "multi")
        run_torrent_case(daemon, tracker, aria2c, workdir)
        log("\nALL PASS: 真实 BT 本地 swarm 测试通过")
    finally:
        daemon.stop()
        tracker.stop()
        if args.keep:
            log(f"保留临时目录：{workdir}")
        else:
            shutil.rmtree(workdir, ignore_errors=True)


if __name__ == "__main__":
    main()
