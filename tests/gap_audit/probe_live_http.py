#!/usr/bin/env python3
"""Isolated read-only live HTTP probe for D30 (Rust vs archived Python).

Starts each server in a temporary CONFIG_PATH directory on a random localhost
port, sends only side-effect-free requests (GET/HEAD/OPTIONS on local admin,
status, static and empty transfer endpoints), and prints a JSON comparison.

Never touches an external host: BIND_ADDR/PORT are loopback, CONFIG_PATH is a
throwaway temp dir. Cloud endpoints are not called.
"""
from __future__ import annotations

import argparse
import http.client
import json
import os
import socket
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REQUESTS = [
    ("GET", "/api/web-auth/status"),
    ("GET", "/api/transfers/summary"),
    ("GET", "/api/settings"),
    ("GET", "/api/logs?limit=1"),
    ("GET", "/api/fs/browse"),
    ("GET", "/api/transfers"),
    ("GET", "/api/transfers/uploads"),
    ("GET", "/api/upload/status?uploadId=nope"),
    ("GET", "/api/strm/config"),
    ("GET", "/api/nonexistent"),
    ("OPTIONS", "/api/settings"),
    ("OPTIONS", "/api/strm/stream"),
    ("HEAD", "/api/settings"),
    ("HEAD", "/qrcode.min.js"),
    ("GET", "/qrcode.min.js"),
    ("GET", "/icon-256.png"),
    ("GET", "/api/integration/health"),
]


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_port(port: int, proc: subprocess.Popen, timeout: float = 20.0) -> None:
    deadline = time.time() + timeout
    while time.time() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"process exited early with {proc.returncode}")
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                return
        except OSError:
            time.sleep(0.15)
    raise RuntimeError("server did not start in time")


def request(port: int, method: str, path: str):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    conn.request(method, path)
    res = conn.getresponse()
    body = res.read()
    headers = {k.lower(): v for k, v in res.getheaders()}
    conn.close()
    interesting = {
        k: headers[k]
        for k in (
            "content-type",
            "content-length",
            "allow",
            "allow-methods",
            "allow-headers",
            "access-control-allow-origin",
            "cache-control",
        )
        if k in headers
    }
    return {
        "method": method,
        "path": path,
        "status": res.status,
        "headers": interesting,
        "body_len": len(body),
        "body_prefix": body[:160].decode("utf-8", "replace"),
    }


def run_target(kind: str, root: Path, exe: Path | None, port: int, tmp: Path):
    config = tmp / f"{kind}.json"
    config.write_text(json.dumps({"download_dir": str(tmp / f"dl_{kind}")}), encoding="utf-8")
    env = os.environ.copy()
    env["CONFIG_PATH"] = str(config)
    env["PORT"] = str(port)
    env["BIND_ADDR"] = "127.0.0.1"
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    env["PYTHONIOENCODING"] = "utf-8"
    env["PYTHONUTF8"] = "1"
    if kind == "rust":
        if exe is None or not exe.exists():
            raise SystemExit(f"Rust binary not found: {exe}")
        proc = subprocess.Popen(
            [str(exe)], cwd=str(root), env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )
    else:
        proc = subprocess.Popen(
            [sys.executable, str(root / "main.py")],
            cwd=str(root),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
    try:
        wait_port(port, proc)
        return [request(port, m, p) for m, p in REQUESTS]
    finally:
        proc.terminate()
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--exe", default="target/debug/guangyapan-rs.exe")
    ap.add_argument("--target", choices=("rust", "legacy", "both"), default="both")
    ap.add_argument("--out")
    args = ap.parse_args()
    root = Path(__file__).resolve().parents[2]
    exe = (root / args.exe).resolve()
    result = {}
    with tempfile.TemporaryDirectory(prefix="d30-live-") as tmpdir:
        tmp = Path(tmpdir)
        targets = ["rust", "legacy"] if args.target == "both" else [args.target]
        for kind in targets:
            port = free_port()
            result[kind] = run_target(
                kind, root, exe if kind == "rust" else None, port, tmp
            )
    payload = json.dumps(result, ensure_ascii=False, indent=2)
    if args.out:
        target = Path(args.out)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(payload + "\n", encoding="utf-8")
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    sys.exit(main())
