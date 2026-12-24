"""Black-box harness for the guangyapan parity judge.

The same tests run against any executable that implements the public entry
contract.  By default they run the legacy Python entry:

    <python> main.py

Override with environment variables:

    PARITY_TARGET_EXE   executable to launch (default: current python)
    PARITY_TARGET_ARGS  argument string (default: "main.py"; use "" for a
                        standalone binary that takes no positional args)
    PARITY_TARGET_CWD   working directory (default: repository root)

Every test gets an isolated temporary directory (config, data, HOME,
download dir) and a local "black-hole" HTTP proxy so no test can reach a real
cloud endpoint.  Requests that bypass the isolation are visible in the mock
proxy request log.

Local server processes are launched with ``BIND_ADDR=127.0.0.1`` by default so
Windows test runs never listen on LAN interfaces (and never trigger Windows
Firewall prompts for each freshly built ``guangyapan-rs`` path).  Tests that
need an explicit bind address can override it through ``env_extra``; the
production fnOS default remains ``0.0.0.0`` in ``src/main.rs``.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S105, S603

import http.client
import http.server
import json
import os
import shlex
import shutil
import signal
import socket
import stat
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
IS_POSIX = os.name == "posix"


class StartupError(RuntimeError):
    """The target executable did not start/serve; never a behavioral verdict."""


DEFAULT_CONFIG = {
    "access_token": "",
    "refresh_token": "",
    "sub": "",
    "expires_at": 0,
    "download_dir": "",
    "port": 8998,
    "use_aria2": True,
    "max_concurrent_downloads": 3,
    "max_concurrent_uploads": 2,
    "upload_limit_kbps": 0,
    "download_limit_kbps": 0,
    "file_page_size": 20,
    "web_password_hash": "",
    "web_session_secret": "",
    "strm_config": {
        "base_url": "",
        "output_dir": "",
        "cloud_parent_id": "",
        "cloud_folder_path": "全部文件",
        "download_subtitles": True,
        "download_metadata": False,
        "overwrite": True,
        "clean_orphans": False,
        "auto_sync_offline": True,
        "schedule_interval_min": 0,
        "use_proxy": False,
    },
    "integration": {
        "enabled": False,
        "stability_seconds": 15,
        "max_attempts": 3,
        "reconcile_interval_seconds": 5,
    },
}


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


def pbkdf2_hash(password, salt_hex=None, iterations=120000):
    """Produce the stored web/integration password hash format of the legacy app."""
    import hashlib
    import secrets

    salt = salt_hex or secrets.token_hex(16)
    digest = hashlib.pbkdf2_hmac(
        "sha256", str(password).encode("utf-8"), bytes.fromhex(salt), iterations
    ).hex()
    return f"pbkdf2_sha256${salt}${digest}"


def make_temp_dir(testcase, prefix="gyp-parity-"):
    path = tempfile.mkdtemp(prefix=prefix)
    testcase.addCleanup(shutil.rmtree, path, True)
    return path


def pair_integration_client(
    server, proposed_dir, client_name="JavSP", client_version="parity-test"
):
    """Run a real pairing approval flow and return client_id/credential/approved_dir.

    Requires the server's integration to be enabled. Admin endpoints are open
    when the web password is disabled (the parity test config default), so no
    session header is needed for approval.
    """
    created = server.request(
        "POST",
        "/api/integration/pair/requests",
        body={
            "client_name": client_name,
            "client_version": client_version,
            "proposed_dir": proposed_dir,
        },
    )
    if created.status != 200:
        raise AssertionError(
            f"pair request creation must return 200, got {created.status}: {created.text}"
        )
    request_id = str((created.json or {}).get("request_id") or "")
    poll_token = str((created.json or {}).get("poll_token") or "")
    if not request_id or not poll_token:
        raise AssertionError(f"pair request missing credentials: {created.text}")
    approved = server.request(
        "POST",
        f"/api/integration/pair/requests/{request_id}/approve",
        body={},
    )
    if approved.status != 200:
        raise AssertionError(
            f"pair approval must return 200, got {approved.status}: {approved.text}"
        )
    polled = server.request(
        "GET",
        f"/api/integration/pair/requests/{request_id}",
        headers={"X-Pair-Token": poll_token},
    )
    if polled.status != 200:
        raise AssertionError(
            f"pair poll must return 200, got {polled.status}: {polled.text}"
        )
    payload = polled.json or {}
    if payload.get("status") != "approved" or not payload.get("credential"):
        raise AssertionError(f"pair poll did not issue a credential: {polled.text}")
    return payload


def base_config(tmp_root, **overrides):
    """Return a copy of the frozen default config with isolated paths."""
    cfg = json.loads(json.dumps(DEFAULT_CONFIG))
    cfg["download_dir"] = str(Path(tmp_root) / "downloads").replace("\\", "/")
    cfg["strm_config"]["output_dir"] = str(Path(tmp_root) / "strm").replace("\\", "/")
    for key, value in overrides.items():
        if isinstance(value, dict) and isinstance(cfg.get(key), dict):
            cfg[key].update(value)
        else:
            cfg[key] = value
    return cfg


class MockNetworkGuard:
    """Local proxy that records and refuses all outbound HTTP(S) requests."""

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
                            "method": kind,
                            "host": self.headers.get("Host", ""),
                            "path": getattr(self, "path", ""),
                        }
                    )

            def _refuse(self):
                body = b'{"error":"parity-network-guard"}'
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

    def stop(self):
        if self._server is not None:
            try:
                self._server.shutdown()
                self._server.server_close()
            except Exception:
                pass
            self._server = None

    def snapshot(self):
        with self._lock:
            return list(self.requests)


class Response:
    def __init__(self, status, headers, body):
        self.status = status
        self.headers = headers
        self.body = body
        self.text = body.decode("utf-8", errors="replace")
        parsed: Any = None
        try:
            parsed = json.loads(self.text) if self.text else None
        except Exception:
            parsed = None
        self.json: Any = parsed

    def header(self, name):
        needle = name.lower()
        for key, value in self.headers:
            if key.lower() == needle:
                return value
        return None


class TargetServer:
    def __init__(
        self,
        tmp_root,
        guard=None,
        config=None,
        port=None,
        set_port=True,
        set_config_path=True,
        prepare_config=True,
        env_extra=None,
        startup_timeout=20.0,
        target_exe=None,
        target_args=None,
        target_cwd=None,
        cloud=None,
    ):
        self.tmp = Path(tmp_root)
        self.data_dir = self.tmp / "data"
        self.config_path = self.data_dir / "config.json"
        self.download_dir = self.tmp / "downloads"
        self.logs_dir = self.tmp / "logs"
        self.home_dir = self.tmp / "home"
        self.appdata_dir = self.tmp / "appdata"
        for directory in (
            self.data_dir,
            self.download_dir,
            self.logs_dir,
            self.home_dir,
            self.appdata_dir,
            self.tmp / "strm",
        ):
            directory.mkdir(parents=True, exist_ok=True)
        self.guard = guard
        self.port = port if port is not None else free_port()
        self.set_port = set_port
        self.set_config_path = set_config_path
        self.prepare_config = prepare_config
        self.target_exe = target_exe
        self.target_args = target_args
        self.target_cwd = target_cwd
        self.cloud = cloud
        self.env_extra = dict(env_extra or {})
        self.startup_timeout = startup_timeout
        self.proc = None
        self._out_path = self.logs_dir / f"server-{self.port}-{int(time.time() * 1000)}.out"
        self._out_file = None
        if config is not None:
            self.write_config(config)

    def write_config(self, config):
        self.data_dir.mkdir(parents=True, exist_ok=True)
        text = json.dumps(config, indent=2, ensure_ascii=False)
        self.config_path.write_text(text, encoding="utf-8")
        try:
            os.chmod(self.config_path, 0o600)
        except Exception:
            pass

    def _build_env(self):
        env = os.environ.copy()
        for key in (
            "CONFIG_PATH",
            "TRIM_PKGVAR",
            "PORT",
            "BIND_ADDR",
            "GUANGYAPAN_INTEGRATION_TOKEN",
            "ALL_PROXY",
            "all_proxy",
            "GUANGYAPAN_TEST_CLOUD_PROXY",
            "GUANGYAPAN_TEST_CLOUD_CA_FILE",
        ):
            env.pop(key, None)
        if self.set_port:
            env["PORT"] = str(self.port)
        if self.set_config_path:
            env["CONFIG_PATH"] = str(self.config_path)
        env["TRIM_PKGVAR"] = str(self.appdata_dir)
        env["HOME"] = str(self.home_dir)
        env["USERPROFILE"] = str(self.home_dir)
        env["PYTHONIOENCODING"] = "utf-8"
        env["PYTHONUNBUFFERED"] = "1"
        env["PYTHONDONTWRITEBYTECODE"] = "1"
        # D61: local test servers bind loopback only by default (Windows must
        # not pop a firewall prompt per worktree/target exe path).  Explicit
        # env_extra below still wins for tests that need another address.
        env["BIND_ADDR"] = "127.0.0.1"
        if self.cloud is not None:
            proxy = self.cloud.url
            env["HTTP_PROXY"] = proxy
            env["HTTPS_PROXY"] = proxy
            env["http_proxy"] = proxy
            env["https_proxy"] = proxy
            env["NO_PROXY"] = "127.0.0.1,localhost,::1"
            env["no_proxy"] = "127.0.0.1,localhost,::1"
            env["SSL_CERT_FILE"] = self.cloud.ca_file
            # D26: Rust only opts into the loopback/private-CA fixture via the
            # explicit dedicated pair; legacy ignores these variables.
            env["GUANGYAPAN_TEST_CLOUD_PROXY"] = proxy
            env["GUANGYAPAN_TEST_CLOUD_CA_FILE"] = self.cloud.ca_file
        elif self.guard is not None:
            proxy = self.guard.url
            env["HTTP_PROXY"] = proxy
            env["HTTPS_PROXY"] = proxy
            env["http_proxy"] = proxy
            env["https_proxy"] = proxy
            env["NO_PROXY"] = "127.0.0.1,localhost,::1"
            env["no_proxy"] = "127.0.0.1,localhost,::1"
            if self._is_rust_target():
                # D26: production Rust ignores generic proxies. Point its
                # explicit test transport at the loopback guard with a valid
                # test root so attempted cloud traffic still hits the guard.
                env["GUANGYAPAN_TEST_CLOUD_PROXY"] = proxy
                env["GUANGYAPAN_TEST_CLOUD_CA_FILE"] = str(
                    REPO_ROOT / "tests" / "fixtures" / "cloud_tls" / "ca.pem"
                )
        env.update(self.env_extra)
        return env

    def _is_rust_target(self):
        exe = self.target_exe or os.environ.get("PARITY_TARGET_EXE") or ""
        name = os.path.basename(str(exe)).lower()
        return bool(name) and "python" not in name

    def target_command(self):
        if self.target_exe is not None:
            if isinstance(self.target_args, list):
                args = list(self.target_args)
            else:
                raw = self.target_args or ""
                args = shlex.split(raw) if raw.strip() else []
            cwd = self.target_cwd or os.environ.get("PARITY_TARGET_CWD") or str(REPO_ROOT)
            return [self.target_exe] + args, cwd
        exe = os.environ.get("PARITY_TARGET_EXE") or sys.executable
        args_raw = os.environ.get("PARITY_TARGET_ARGS")
        if args_raw is None:
            args_raw = "main.py"
        args = shlex.split(args_raw) if args_raw.strip() else []
        cwd = os.environ.get("PARITY_TARGET_CWD") or str(REPO_ROOT)
        return [exe] + args, cwd

    def spawn(self):
        """Spawn the target without waiting for readiness."""
        command, cwd = self.target_command()
        self._out_file = open(self._out_path, "wb")  # noqa: SIM115
        self.proc = subprocess.Popen(
            command,
            cwd=cwd,
            env=self._build_env(),
            stdin=subprocess.DEVNULL,
            stdout=self._out_file,
            stderr=subprocess.STDOUT,
        )
        return self

    def start(self):
        self.spawn()
        proc = self.proc
        assert proc is not None
        deadline = time.time() + self.startup_timeout
        last_error = None
        while time.time() < deadline:
            rc = proc.poll()
            if rc is not None:
                raise StartupError(
                    f"target exited before serving (rc={rc}): {self.output()[-2000:]}"
                )
            try:
                resp = self.request("GET", "/api/web-auth/status", timeout=1)
                if resp.status == 200:
                    return self
                last_error = f"HTTP {resp.status}"
            except Exception as exc:  # connection refused during startup
                last_error = str(exc)
            time.sleep(0.05)
        self.kill()
        raise StartupError(
            f"target did not serve on port {self.port} within "
            f"{self.startup_timeout}s ({last_error}): {self.output()[-2000:]}"
        )

    def request(self, method, path, body=None, headers=None, timeout=5):
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=timeout)
        try:
            headers = dict(headers or {})
            payload = None
            if isinstance(body, (dict, list)):
                payload = json.dumps(body).encode("utf-8")
                headers.setdefault("Content-Type", "application/json")
            elif isinstance(body, str):
                payload = body.encode("utf-8")
            elif body is not None:
                payload = body
            conn.request(method, path, body=payload, headers=headers)
            resp = conn.getresponse()
            raw = resp.read()
            return Response(resp.status, list(resp.getheaders()), raw)
        finally:
            conn.close()

    def output(self):
        try:
            if self._out_file is not None:
                self._out_file.flush()
            return self._out_path.read_text(encoding="utf-8", errors="replace")
        except Exception:
            return ""

    def alive(self):
        return self.proc is not None and self.proc.poll() is None

    def signal_terminate(self):
        """Ask the process to stop the graceful way (SIGTERM on POSIX)."""
        proc = self.proc
        assert proc is not None
        if IS_POSIX:
            proc.send_signal(signal.SIGTERM)
        else:
            proc.terminate()

    def wait_exit(self, timeout=8.0):
        proc = self.proc
        assert proc is not None
        try:
            proc.wait(timeout=timeout)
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

    def read_config(self):
        return json.loads(self.config_path.read_text(encoding="utf-8"))

    def config_mode(self):
        return stat.S_IMODE(os.stat(self.config_path).st_mode)


class OccupiedPort:
    """Hold a TCP port occupied so another bind attempt must fail."""

    def __init__(self):
        self.sock = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        exclusive = getattr(socket, "SO_EXCLUSIVEADDRUSE", None)
        if exclusive is not None:
            self.sock.setsockopt(socket.SOL_SOCKET, exclusive, 1)
        self.sock.bind(("127.0.0.1", 0))
        self.sock.listen(1)
        self.port = self.sock.getsockname()[1]

    def close(self):
        try:
            self.sock.close()
        except Exception:
            pass


def cookie_from_response(resp):
    value = resp.header("Set-Cookie") or ""
    if not value:
        return ""
    return value.split(";", 1)[0]
