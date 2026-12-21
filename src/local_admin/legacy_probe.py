"""Isolated legacy HTTP probe for the D3 local-admin routes.

Starts the frozen `a422a06` Python handler on a loopback port with a synthetic
in-memory app (no cloud login, no NAS, no real config) and prints normalized
responses for the routes implemented in this module. Run from the repo root:

    PYTHONDONTWRITEBYTECODE=1 python src/local_admin/legacy_probe.py
"""

import io
import json
import os
import re
import sys
import tempfile
import threading
import urllib.error
import urllib.parse
import urllib.request
from http.server import ThreadingHTTPServer

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.dirname(os.path.abspath(__file__))))
if REPO_ROOT not in sys.path:
    sys.path.insert(0, REPO_ROOT)

from guangyapan import web_server as ws  # noqa: E402


class FakeApp:
    def __init__(self, download_dir):
        self.logger = ws.AppLogger()
        self.download_dir = download_dir

    def is_web_password_enabled(self):
        return False

    def verify_web_session_token(self, _tok):
        return True

    def log(self, level, category, message, details=""):
        self.logger.log(level, category, message, details)


def normalize(value):
    if isinstance(value, dict):
        out = {}
        for key, item in value.items():
            if key in ("time", "ts"):
                out[key] = "<time>"
            elif key in ("freeBytes", "totalBytes"):
                out[key] = 0
            else:
                out[key] = normalize(item)
        return out
    if isinstance(value, list):
        return [normalize(item) for item in value]
    if isinstance(value, str):
        value = value.replace("\\", "/")
        value = re.sub(r"# 导出时间: .*", "# 导出时间: <time>", value)
        value = re.sub(r"^\[\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\]", "[<time>]", value, flags=re.M)
        return value
    return value


def call(base, method, path, body=None):
    data = None if body is None else json.dumps(body).encode("utf-8")
    headers = {"Content-Type": "application/json"} if data is not None else {}
    req = urllib.request.Request(base + path, data=data, headers=headers, method=method)  # noqa: S310
    try:
        with urllib.request.urlopen(req, timeout=5) as resp:  # noqa: S310
            raw = resp.read().decode("utf-8")
            try:
                parsed = json.loads(raw)
            except ValueError:
                parsed = raw
            return {"status": resp.status, "body": normalize(parsed)}
    except urllib.error.HTTPError as err:
        raw = err.read().decode("utf-8")
        try:
            parsed = json.loads(raw)
        except ValueError:
            parsed = raw
        return {"status": err.code, "body": normalize(parsed)}


def main():
    real_stdout = sys.stdout
    sys.stdout = io.StringIO()
    sys.stderr = io.StringIO()
    ws.fix_permissions = lambda _path: None
    root = tempfile.mkdtemp(prefix="d3-legacy-").replace("\\", "/")
    app = FakeApp(root)
    ws.RequestHandler.app = app  # type: ignore[assignment]
    server = ThreadingHTTPServer(("127.0.0.1", 0), ws.RequestHandler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    base = f"http://127.0.0.1:{server.server_address[1]}"
    quoted_root = urllib.parse.quote(root, safe="")
    try:
        app.log("INFO", "system", "系统启动", "")
        results = {}
        results["report"] = call(
            base,
            "POST",
            "/api/logs/report",
            {"category": "download", "level": "warning", "message": "前端告警", "details": "详情"},
        )
        results["report_default"] = call(base, "POST", "/api/logs/report", {})
        results["logs"] = call(base, "GET", "/api/logs")
        results["logs_filtered"] = call(
            base,
            "GET",
            "/api/logs?category=download&level=WARNING&keyword="
            + urllib.parse.quote("前端", safe="")
            + "&limit=1&since_id=1",
        )
        results["logs_export"] = call(base, "GET", "/api/logs/export")
        results["logs_clear"] = call(base, "POST", "/api/logs/clear", {})
        results["logs_after_clear"] = call(base, "GET", "/api/logs")
        results["check_file_missing"] = call(
            base,
            "GET",
            "/api/fs/check-file?fileName=" + urllib.parse.quote("a/b:c.txt", safe=""),
        )
        for name in ("a_b_c.txt", "a_b_c (1).txt"):
            with open(os.path.join(root, name), "wb") as handle:
                handle.write(b"abc")
        results["check_file_collision"] = call(
            base,
            "GET",
            "/api/fs/check-file?targetDir="
            + quoted_root
            + "&fileName="
            + urllib.parse.quote("a/b:c.txt", safe=""),
        )
        results["mkdir_ok"] = call(
            base, "POST", "/api/fs/mkdir", {"path": root + "/新目录"}
        )
        results["mkdir_empty"] = call(base, "POST", "/api/fs/mkdir", {})
        results["browse"] = call(
            base, "GET", f"/api/fs/browse?path={quoted_root}&includeFiles=1"
        )
        real_stdout.buffer.write(
            json.dumps(results, ensure_ascii=False, indent=2, sort_keys=True).encode("utf-8")
        )
        real_stdout.buffer.write(b"\n")
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    sys.exit(main())
