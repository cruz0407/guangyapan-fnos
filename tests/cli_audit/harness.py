"""Independent D10 CLI audit harness (Rust binary and sealed legacy baseline).

Only reads the repository and writes to temporary directories. No real cloud,
NAS, or public network is used. The fake cloud is a loopback TLS server with a
throwaway CA reused read-only from tests/parity/mock_cloud.py.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import http.client
import http.server
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
IS_POSIX = os.name == "posix"

sys.path.insert(0, str(REPO_ROOT))
from tests.parity.mock_cloud import FakeCloud  # noqa: E402


def target_kind():
    return os.environ.get("AUDIT_TARGET", "rust").strip().lower()


def rust_binary():
    override = os.environ.get("AUDIT_RUST_CLI")
    if override:
        path = Path(override)
    else:
        name = "guangyapan-rs.exe" if os.name == "nt" else "guangyapan-rs"
        path = REPO_ROOT / "target" / "debug" / name
    if not path.is_file():
        raise RuntimeError(f"Rust CLI binary missing: {path}; run cargo build --locked")
    return path


def legacy_dir():
    override = os.environ.get("AUDIT_LEGACY_DIR")
    if override:
        return Path(override)
    return REPO_ROOT


def cli_command(args):
    if target_kind() == "legacy":
        return [sys.executable, str(legacy_dir() / "cli.py"), *args]
    return [str(rust_binary()), *args]


def make_temp_dir(testcase, prefix="gyp-d10-"):
    path = tempfile.mkdtemp(prefix=prefix)
    testcase.addCleanup(shutil.rmtree, path, True)
    return path


def free_port():
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]
    finally:
        sock.close()


def port_is_free(port):
    sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    try:
        sock.bind(("127.0.0.1", port))
        return True
    except OSError:
        return False
    finally:
        sock.close()


class ProxyGuard:
    """Loopback proxy that records every connection attempt and refuses it."""

    def __init__(self):
        self.requests = []
        self._lock = threading.Lock()
        self._server = None
        self._thread = None

    @property
    def url(self):
        server = self._server
        assert server is not None
        host, port = server.server_address[:2]
        return f"http://{host}:{port}"

    def start(self):
        guard = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.0"

            def log_message(self, format, *args):
                return

            def _record(self, kind):
                with guard._lock:
                    guard.requests.append(
                        {
                            "kind": kind,
                            "host": self.headers.get("Host", ""),
                            "path": getattr(self, "path", ""),
                        }
                    )

            def _refuse(self):
                body = b'{"error":"cli-audit-network-guard"}'
                self.send_response(502)
                self.send_header("Content-Type", "application/json")
                self.send_header("Content-Length", str(len(body)))
                self.end_headers()
                try:
                    self.wfile.write(body)
                except Exception:
                    pass

            def do_CONNECT(self):
                self._record("CONNECT")
                self._refuse()

            def do_GET(self):
                self._record("GET")
                self._refuse()

            def do_POST(self):
                self._record("POST")
                self._refuse()

        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self._thread = threading.Thread(target=self._server.serve_forever, daemon=True)
        self._thread.start()
        return self

    def snapshot(self):
        with self._lock:
            return list(self.requests)

    def stop(self):
        if self._server is not None:
            try:
                self._server.shutdown()
                self._server.server_close()
            except Exception:
                pass
            self._server = None


def isolated_env(tmp, guard=None, extra=None):
    env = os.environ.copy()
    for key in (
        "CONFIG_PATH",
        "PORT",
        "BIND_ADDR",
        "TRIM_PKGVAR",
        "ALL_PROXY",
        "all_proxy",
        "GUANGYAPAN_INTEGRATION_TOKEN",
        "SSL_CERT_FILE",
        "GUANGYAPAN_TEST_CLOUD_PROXY",
        "GUANGYAPAN_TEST_CLOUD_CA_FILE",
    ):
        env.pop(key, None)
    home = os.path.join(tmp, "home")
    os.makedirs(home, exist_ok=True)
    os.makedirs(os.path.join(tmp, "appdata"), exist_ok=True)
    env["HOME"] = home
    env["USERPROFILE"] = home
    env["TRIM_PKGVAR"] = os.path.join(tmp, "appdata")
    env["PYTHONIOENCODING"] = "utf-8"
    env["PYTHONUNBUFFERED"] = "1"
    env["PYTHONDONTWRITEBYTECODE"] = "1"
    # D61: local CLI/server test processes bind loopback only by default; an
    # explicit extra_env BIND_ADDR still overrides this below.
    env["BIND_ADDR"] = "127.0.0.1"
    if target_kind() == "legacy":
        env["PYTHONPATH"] = str(legacy_dir())
    if guard is not None:
        if target_kind() == "rust":
            # D26: production Rust ignores generic proxies/CA files. Use the
            # explicit test-only proxy knob without a CA so the client fails
            # closed before any CONNECT instead of reaching the real API.
            env["GUANGYAPAN_TEST_CLOUD_PROXY"] = guard.url
            env["GUANGYAPAN_TEST_CLOUD_CA_FILE"] = ""
        else:
            env["HTTP_PROXY"] = guard.url
            env["HTTPS_PROXY"] = guard.url
            env["http_proxy"] = guard.url
            env["https_proxy"] = guard.url
            env["NO_PROXY"] = "127.0.0.1,localhost,::1"
            env["no_proxy"] = "127.0.0.1,localhost,::1"
    if extra:
        for key, value in extra.items():
            if value is None:
                env.pop(key, None)
            else:
                env[key] = value
    return env


def run_cli(args, tmp, guard=None, extra_env=None, timeout=40, cwd=None):
    env = isolated_env(tmp, guard, extra_env)
    return subprocess.run(
        cli_command(args),
        cwd=cwd or REPO_ROOT,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


class ServerHandle:
    def __init__(self, tmp, args, port, guard=None, extra_env=None, timeout=20.0):
        self.tmp = tmp
        self.port = port
        self.proc = None
        self._out_path = os.path.join(
            tmp, "logs", f"audit-server-{port}-{int(time.time() * 1000)}.out"
        )
        os.makedirs(os.path.dirname(self._out_path), exist_ok=True)
        self._out_file = None
        self._guard = guard
        self._args = args
        self._extra_env = extra_env
        self._timeout = timeout

    def start(self):
        env = isolated_env(self.tmp, self._guard, self._extra_env)
        self._out_file = open(self._out_path, "wb")  # noqa: SIM115
        self.proc = subprocess.Popen(
            cli_command(self._args),
            cwd=REPO_ROOT,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=self._out_file,
            stderr=subprocess.STDOUT,
        )
        deadline = time.time() + self._timeout
        last_error = None
        while time.time() < deadline:
            rc = self.proc.poll()
            if rc is not None:
                raise RuntimeError(
                    f"server exited before serving (rc={rc}): {self.output()[-1500:]}"
                )
            try:
                resp = self.request("GET", "/api/web-auth/status", timeout=1)
                if resp[0] == 200:
                    return self
                last_error = f"HTTP {resp[0]}"
            except Exception as exc:
                last_error = str(exc)
            time.sleep(0.05)
        self.kill()
        raise RuntimeError(
            f"server did not serve port {self.port} within {self._timeout}s "
            f"({last_error}): {self.output()[-1500:]}"
        )

    def request(self, method, path, body=None, headers=None, timeout=5):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
        try:
            headers = dict(headers or {})
            payload = None
            if isinstance(body, (dict, list)):
                payload = json.dumps(body).encode("utf-8")
                headers.setdefault("Content-Type", "application/json")
            conn.request(method, path, body=payload, headers=headers)
            resp = conn.getresponse()
            raw = resp.read()
            return resp.status, list(resp.getheaders()), raw
        finally:
            conn.close()

    def output(self):
        try:
            if self._out_file is not None:
                self._out_file.flush()
            return Path(self._out_path).read_text(encoding="utf-8", errors="replace")
        except Exception:
            return ""

    def terminate(self):
        proc = self.proc
        if proc is None:
            return None
        if proc.poll() is None:
            if IS_POSIX:
                proc.send_signal(signal.SIGTERM)
            else:
                proc.terminate()
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            self.kill()
            return None
        return proc.returncode

    def kill(self):
        if self.proc is not None and self.proc.poll() is None:
            try:
                self.proc.kill()
            except Exception:
                pass
            try:
                self.proc.wait(timeout=5)
            except Exception:
                pass

    def wait_port_closed(self, timeout=5.0):
        deadline = time.time() + timeout
        while time.time() < deadline:
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.2):
                    pass
                time.sleep(0.05)
            except OSError:
                return True
        return False

    def cleanup(self):
        self.kill()
        if self._out_file is not None:
            try:
                self._out_file.close()
            except Exception:
                pass
            self._out_file = None


class AuditFakeCloud(FakeCloud):
    """FakeCloud with the extra endpoints and knobs used by CLI subcommands."""

    def __init__(self):
        super().__init__()
        self.file_list_error: str | None = None
        self.create_dir_response: dict | None = None
        self.download_no_url: bool = False
        self.flash_upload: bool = True
        self.upload_token_code: int = 0
        self.upload_token_provider: int = 0
        self.upload_token_msg: str = "success"
        self.upload_info_code: int = 0
        self.resolve_torrent_response = {
            "code": 0,
            "data": {
                "btResInfo": {
                    "infoHash": "0123456789ABCDEF0123456789ABCDEF01234567",
                    "title": "Pack",
                    "fileName": "Pack",
                    "subfilesNum": 1,
                    "subfiles": [{"fileIndex": 0, "fileName": "A.mp4", "fileSize": 5}],
                }
            },
        }

    def _respond(self, method, path, body):
        if path.endswith("/userres/v1/file/get_file_list"):
            if self.file_list_error is not None:
                return {"code": 1, "msg": self.file_list_error}
            return super()._respond(method, path, body)
        if path.endswith("/userres/v1/file/create_dir"):
            if self.create_dir_response is not None:
                return self.create_dir_response
            return {"code": 0, "msg": "success", "data": {"fileId": "dir-1"}}
        if path.endswith("/cloudcollection/v1/resolve_torrent"):
            return self.resolve_torrent_response
        if path.endswith("/userres/v2/get_res_center_token"):
            if self.upload_token_code == 156:
                return {"code": 156, "data": {"fileId": "instant-1"}}
            if self.upload_token_code != 0:
                return {"code": self.upload_token_code, "msg": self.upload_token_msg}
            return {
                "code": 0,
                "data": {"taskId": "ut-1", "provider": self.upload_token_provider},
            }
        if path.endswith("/userres/v1/check_can_flash_upload"):
            return {"code": 0, "data": {"canFlashUpload": bool(self.flash_upload)}}
        if path.endswith("/userres/v1/file/get_info_by_task_id"):
            if self.upload_info_code != 0:
                return {"code": self.upload_info_code, "msg": "verify failed"}
            return {
                "code": 0,
                "data": {
                    "fileId": "uf-1",
                    "fileName": str((body or {}).get("taskId") or "ut-1"),
                    "fileSize": 11,
                },
            }
        if path.endswith("/userres/v1/get_res_download_url") and self.download_no_url:
            return {"code": 0, "data": {}}
        return super()._respond(method, path, body)


def cloud_env(cloud):
    proxy = cloud.url
    # Legacy Python reads the generic proxy/CA variables; the Rust client (D26)
    # opts into the loopback/private-CA test transport only via this explicit
    # dedicated pair. Both are set so neither target can reach the real API.
    return {
        "HTTP_PROXY": proxy,
        "HTTPS_PROXY": proxy,
        "http_proxy": proxy,
        "https_proxy": proxy,
        "NO_PROXY": "127.0.0.1,localhost,::1",
        "no_proxy": "127.0.0.1,localhost,::1",
        "SSL_CERT_FILE": cloud.ca_file,
        "GUANGYAPAN_TEST_CLOUD_PROXY": proxy,
        "GUANGYAPAN_TEST_CLOUD_CA_FILE": cloud.ca_file,
    }
