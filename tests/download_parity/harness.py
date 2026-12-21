"""Local-only harness for the download execution-chain parity judge.

Scope: ``tests/download_parity/`` only.  Every test uses:

* a loopback HTTP file source (``MockFileSource``) that serves deterministic
  real bytes and can truncate / fail / stall on demand;
* an isolated temporary directory per test;
* a ``NetworkGuard`` that refuses any ``connect()`` outside 127.0.0.0/8 so no
  test can reach a real cloud endpoint;
* an optional external-downloader double (``install_aria2_stub``) that obeys
  the aria2c argv/stdout contract and really fetches the bytes over loopback.

The module under test can be redirected to a disposable copy with
``DOWNLOAD_PARITY_MODULE_ROOT`` (used by the negative-control runner).
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S603, S108, UP031, UP035, UP006, UP007
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false

import hashlib
import http.server
import os
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
IS_POSIX = os.name == "posix"
DEFAULT_UA = (
    "GuangShanYun/1.0.0 Mozilla/5.0 (Windows NT 10.0; Win64; x64) "
    "AppleWebKit/537.36"
)


# --------------------------------------------------------------------------- #
# module loader (supports a mutated disposable copy)
# --------------------------------------------------------------------------- #
_MODULE_CACHE = {}


def module_root() -> Path:
    return Path(os.environ.get("DOWNLOAD_PARITY_MODULE_ROOT") or REPO_ROOT)


def load_legacy():
    """Import ``guangyapan.downloader`` / ``ratelimit`` / ``web_server``.

    The modules always come from :func:`module_root`, never from whatever is
    installed in site-packages, and stale ``guangyapan.*`` entries are evicted
    so a mutated copy is really exercised.
    """
    root = str(module_root())
    if root in _MODULE_CACHE:
        return _MODULE_CACHE[root]
    for name in list(sys.modules):
        if name == "guangyapan" or name.startswith("guangyapan."):
            del sys.modules[name]
    sys.path.insert(0, root)
    try:
        import guangyapan.downloader as downloader
        import guangyapan.ratelimit as ratelimit
        import guangyapan.web_server as web_server
    finally:
        try:
            sys.path.remove(root)
        except ValueError:
            pass
    _MODULE_CACHE[root] = (downloader, ratelimit, web_server)
    return _MODULE_CACHE[root]


# --------------------------------------------------------------------------- #
# deterministic payloads
# --------------------------------------------------------------------------- #
def payload(size: int, seed: str = "dlp") -> bytes:
    """Deterministic non-repeating-looking bytes of exactly ``size``."""
    digest = hashlib.sha256(seed.encode("utf-8")).digest()
    block = bytes((i * 131 + digest[i % 32]) % 256 for i in range(4096))
    if size <= 0:
        return b""
    reps = size // len(block) + 1
    return (block * reps)[:size]


# --------------------------------------------------------------------------- #
# outbound network guard
# --------------------------------------------------------------------------- #
def _is_loopback(host: str) -> bool:
    return (
        host in ("localhost", "::1", "")
        or host.startswith(("127.", "::ffff:127."))
    )


class NetworkGuard:
    """Record and refuse any socket connect() that leaves the loopback range."""

    def __init__(self):
        self.attempted = []
        self._orig = None  # type: ignore[assignment]

    def __enter__(self):
        guard = self
        self._orig = socket.socket.connect

        def guarded(sock, address, *a, **k):
            if isinstance(address, tuple) and address:
                host = str(address[0])
                port = address[1] if len(address) > 1 else None
            else:
                host, port = str(address), -1
            if not _is_loopback(host):
                guard.attempted.append((host, port))
                raise OSError("blocked external network access to %s:%s" % (host, port))
            return guard._orig(sock, address, *a, **k)  # type: ignore[misc]

        socket.socket.connect = guarded
        return self

    def __exit__(self, *exc):
        socket.socket.connect = self._orig
        return False


# --------------------------------------------------------------------------- #
# local mock HTTP file source
# --------------------------------------------------------------------------- #
class MockFileSource:
    """Loopback HTTP file source with deterministic, observable behavior.

    Routes (all GET):
      /file?size=&seed=&chunks=&delay=
          Normal 200 with Content-Length; optional chunked pacing.
      /trunc?size=&seed=&cut=
          Declares Content-Length=size, sends ``cut`` bytes then hard-closes.
      /nolen?size=&seed=
          No Content-Length, sends ``size`` bytes, closes connection.
      /status?code=404|500
          Error status with a short body.
      /flaky?key=&fail=&size=&seed=
          First ``fail`` requests for ``key`` return 500, then normal 200.
      /range?size=&seed=
          Advertises Accept-Ranges/ETag and serves a single ``Range: bytes=N-``
          request as 206 with Content-Range; 416 when N >= size.
      /ignore-range?size=&seed=
          Advertises Accept-Ranges but always answers 200 with the full body,
          even when the client sends ``Range`` (server-ignores-Range case).
      /range-trunc?size=&cut=&seed=
          Answers 206 with a full Content-Range but ends the body ``cut`` bytes
          early, then hard-closes the socket (known-length short 206).
    """

    def __init__(self):
        self.lock = threading.Lock()
        self.requests = []  # list of dicts: method/path/query/headers/ts
        self.bytes_served = {}  # path -> bytes actually written to socket
        self._flaky = {}
        self._started = threading.Event()
        outer = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, *args):
                pass

            def do_GET(self):
                outer._handle(self)

            def do_HEAD(self):
                outer._handle(self, head_only=True)

        self.server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.server.daemon_threads = True
        self.port = self.server.server_address[1]
        self.thread = threading.Thread(target=self.server.serve_forever, daemon=True)
        self.thread.start()

    # -- helpers ---------------------------------------------------------- #
    def url(self, path: str) -> str:
        return "http://127.0.0.1:%d%s" % (self.port, path)

    def file_url(self, size: int, seed: str = "dlp", chunks: int = 1, delay: float = 0.0) -> str:
        q = {"size": size, "seed": seed}
        if chunks > 1:
            q["chunks"] = chunks
            q["delay"] = delay
        return self.url("/file?" + urllib.parse.urlencode(q))

    def trunc_url(self, size: int, cut: int, seed: str = "dlp") -> str:
        return self.url("/trunc?" + urllib.parse.urlencode({"size": size, "cut": cut, "seed": seed}))

    def nolen_url(self, size: int, seed: str = "dlp") -> str:
        return self.url("/nolen?" + urllib.parse.urlencode({"size": size, "seed": seed}))

    def status_url(self, code: int) -> str:
        return self.url("/status?code=%d" % code)

    def flaky_url(self, key: str, fail: int, size: int, seed: str = "dlp") -> str:
        return self.url("/flaky?" + urllib.parse.urlencode(
            {"key": key, "fail": fail, "size": size, "seed": seed}))

    def range_url(self, size: int, seed: str = "dlp") -> str:
        return self.url("/range?" + urllib.parse.urlencode({"size": size, "seed": seed}))

    def ignore_range_url(self, size: int, seed: str = "dlp") -> str:
        return self.url("/ignore-range?" + urllib.parse.urlencode({"size": size, "seed": seed}))

    def range_trunc_url(self, size: int, cut: int, seed: str = "dlp") -> str:
        return self.url("/range-trunc?" + urllib.parse.urlencode({"size": size, "cut": cut, "seed": seed}))

    def requests_for(self, path_prefix: str = "/"):
        with self.lock:
            return [r for r in self.requests if r["path"].startswith(path_prefix)]

    def count(self) -> int:
        with self.lock:
            return len(self.requests)

    def close(self):
        try:
            self.server.shutdown()
        except Exception:
            pass
        try:
            self.server.server_close()
        except Exception:
            pass

    # -- handler ---------------------------------------------------------- #
    def _record(self, handler):
        parsed = urllib.parse.urlparse(handler.path)
        entry = {
            "method": handler.command,
            "path": parsed.path,
            "query": urllib.parse.parse_qs(parsed.query),
            "headers": {k.lower(): v for k, v in handler.headers.items()},
            "ts": time.time(),
        }
        with self.lock:
            self.requests.append(entry)
        return parsed, entry

    def _add_served(self, path, n):
        with self.lock:
            self.bytes_served[path] = self.bytes_served.get(path, 0) + n

    @staticmethod
    def _qint(query, key, default=0):
        try:
            return int((query.get(key) or [default])[0])
        except (TypeError, ValueError):
            return default

    @staticmethod
    def _qfloat(query, key, default=0.0):
        try:
            return float((query.get(key) or [default])[0])
        except (TypeError, ValueError):
            return default

    def _stream(self, handler, path, payload_bytes, chunks=1, delay=0.0):
        """Write payload in ``chunks`` slices, optionally pacing between them."""
        if chunks <= 1:
            handler.wfile.write(payload_bytes)
            handler.wfile.flush()
            self._add_served(path, len(payload_bytes))
            return
        step = max(1, (len(payload_bytes) + chunks - 1) // chunks)
        for off in range(0, len(payload_bytes), step):
            piece = payload_bytes[off:off + step]
            try:
                handler.wfile.write(piece)
                handler.wfile.flush()
            except Exception:
                return
            self._add_served(path, len(piece))
            if delay > 0:
                time.sleep(delay)

    def _hard_close(self, handler):
        try:
            handler.wfile.flush()
        except Exception:
            pass
        try:
            handler.connection.shutdown(socket.SHUT_RDWR)
        except Exception:
            pass
        try:
            handler.connection.close()
        except Exception:
            pass
        handler.close_connection = True

    def _handle(self, handler, head_only=False):
        parsed, entry = self._record(handler)
        path = parsed.path
        q = entry["query"]
        try:
            if path == "/file":
                size = self._qint(q, "size")
                seed = (q.get("seed") or ["dlp"])[0]
                chunks = self._qint(q, "chunks", 1)
                delay = self._qfloat(q, "delay", 0.0)
                data = payload(size, seed)
                handler.send_response(200)
                handler.send_header("Content-Type", "application/octet-stream")
                handler.send_header("Content-Length", str(size))
                handler.end_headers()
                if head_only:
                    return
                self._stream(handler, path, data, chunks, delay)
                return

            if path == "/trunc":
                size = self._qint(q, "size")
                cut = self._qint(q, "cut")
                seed = (q.get("seed") or ["dlp"])[0]
                data = payload(size, seed)
                handler.send_response(200)
                handler.send_header("Content-Type", "application/octet-stream")
                handler.send_header("Content-Length", str(size))
                handler.end_headers()
                if head_only:
                    return
                piece = data[:cut]
                handler.wfile.write(piece)
                handler.wfile.flush()
                self._add_served(path, len(piece))
                self._hard_close(handler)
                return

            if path == "/nolen":
                size = self._qint(q, "size")
                seed = (q.get("seed") or ["dlp"])[0]
                data = payload(size, seed)
                handler.send_response(200)
                handler.send_header("Content-Type", "application/octet-stream")
                handler.send_header("Connection", "close")
                handler.end_headers()
                if head_only:
                    return
                handler.wfile.write(data)
                handler.wfile.flush()
                self._add_served(path, len(data))
                self._hard_close(handler)
                return

            if path == "/status":
                code = self._qint(q, "code", 500)
                body = b"mock error %d" % code
                handler.send_response(code)
                handler.send_header("Content-Length", str(len(body)))
                handler.end_headers()
                if not head_only:
                    handler.wfile.write(body)
                return

            if path == "/flaky":
                key = (q.get("key") or ["k"])[0]
                fail = self._qint(q, "fail", 1)
                size = self._qint(q, "size")
                seed = (q.get("seed") or ["dlp"])[0]
                with self.lock:
                    seen = self._flaky.get(key, 0)
                    self._flaky[key] = seen + 1
                if seen < fail:
                    body = b"mock transient failure"
                    handler.send_response(500)
                    handler.send_header("Content-Length", str(len(body)))
                    handler.end_headers()
                    if not head_only:
                        handler.wfile.write(body)
                    return
                data = payload(size, seed)
                handler.send_response(200)
                handler.send_header("Content-Type", "application/octet-stream")
                handler.send_header("Content-Length", str(size))
                handler.end_headers()
                if not head_only:
                    self._stream(handler, path, data)
                return

            if path in ("/range", "/ignore-range", "/range-trunc"):
                size = self._qint(q, "size")
                seed = (q.get("seed") or ["dlp"])[0]
                data = payload(size, seed)
                rng = entry["headers"].get("range", "")
                start = 0
                if rng.startswith("bytes="):
                    try:
                        start = int(rng[6:].split("-")[0] or 0)
                    except ValueError:
                        start = 0
                etag = '"dlp-%s-%d"' % (seed, size)
                if_range = entry["headers"].get("if-range", "")
                if if_range and if_range.strip() != etag:
                    start = 0  # stale validator: full 200 per RFC 7233
                if path == "/ignore-range":
                    start = 0
                if path == "/range-trunc":
                    if start <= 0:
                        start = 1
                    total_from = size - start
                    body = data[start:start + self._qint(q, "cut", 1)]
                    handler.send_response(206)
                    handler.send_header("Content-Range", "bytes %d-%d/%d" % (start, size - 1, size))
                    handler.send_header("Content-Length", str(total_from))
                    handler.send_header("ETag", etag)
                    handler.end_headers()
                    if head_only:
                        return
                    handler.wfile.write(body)
                    handler.wfile.flush()
                    self._add_served(path, len(body))
                    self._hard_close(handler)
                    return
                if start > 0:
                    if start >= size:
                        handler.send_response(416)
                        handler.send_header("Content-Range", "bytes */%d" % size)
                        handler.send_header("Content-Length", "0")
                        handler.end_headers()
                        return
                    piece = data[start:]
                    handler.send_response(206)
                    handler.send_header("Accept-Ranges", "bytes")
                    handler.send_header("ETag", etag)
                    handler.send_header("Content-Range", "bytes %d-%d/%d" % (start, size - 1, size))
                    handler.send_header("Content-Length", str(len(piece)))
                    handler.end_headers()
                    if not head_only:
                        self._stream(handler, path, piece)
                    return
                handler.send_response(200)
                handler.send_header("Accept-Ranges", "bytes")
                handler.send_header("ETag", etag)
                handler.send_header("Content-Length", str(size))
                handler.end_headers()
                if not head_only:
                    self._stream(handler, path, data)
                return

            handler.send_response(404)
            handler.send_header("Content-Length", "0")
            handler.end_headers()
        except (BrokenPipeError, ConnectionResetError, ConnectionAbortedError, OSError):
            # The client cancelled or the test closed the socket; never fatal.
            try:
                handler.close_connection = True
            except Exception:
                pass


def closed_port_url():
    """A loopback URL on a port nothing listens on (connection refused)."""
    sock = socket.socket()
    sock.bind(("127.0.0.1", 0))
    port = sock.getsockname()[1]
    sock.close()
    return "http://127.0.0.1:%d/file?size=10" % port


# --------------------------------------------------------------------------- #
# aria2c test double (real HTTP fetch; same argv/stdout/exit contract)
# --------------------------------------------------------------------------- #
_ARIA2_PY_STUB = r'''#!/usr/bin/env python3
"""python aria2c double: real HTTP fetch, aria2-style stdout, deterministic modes."""
import os, sys, time, urllib.request, urllib.error, json

args = sys.argv[1:]
d = out = url = None
for a in args:
    if a.startswith("--dir="):
        d = a[6:]
    elif a.startswith("--out="):
        out = a[6:]
    elif a.startswith("http://") or a.startswith("https://"):
        url = a

rec = os.environ.get("DLP_ARIA2_RECORD")
if rec:
    with open(rec, "a", encoding="utf-8") as f:
        f.write("INVOKE\n")
        for a in args:
            f.write(a + "\n")
        f.write("END\n")

mode = os.environ.get("DLP_ARIA2_MODE") or "ok"
if d is None or out is None or url is None:
    sys.stderr.write("aria2 stub: missing --dir/--out/url\n")
    sys.exit(28)

path = os.path.join(d, out)
capture = os.environ.get("DLP_ARIA2_CAPTURE_PREEXIST")
if capture:
    with open(capture, "w", encoding="utf-8") as f:
        f.write(json.dumps({
            "output_exists": os.path.exists(path),
            "control_exists": os.path.exists(path + ".aria2"),
        }))

if mode == "fail":
    sys.stdout.write("[#dlp001 0B/0B(0%) CN:1 DL:0B]\n")
    sys.stdout.flush()
    sys.exit(23)
if mode == "http404":
    sys.exit(3)

delay = 0.25 if mode == "slow" else 0.0
try:
    req = urllib.request.Request(url, headers={"User-Agent": "aria2/1.37.0"})
    resp = urllib.request.urlopen(req, timeout=15)
except urllib.error.HTTPError as e:
    sys.stderr.write("aria2 stub: http error %s\n" % e.code)
    sys.exit(3)

sys.stdout.write("[dlp-stub] warming up 0%\n")
sys.stdout.flush()
total = int(resp.headers.get("Content-Length") or 0)
got = 0
try:
    with open(path, "wb") as f:
        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            f.write(chunk)
            f.flush()
            got += len(chunk)
            pct = int(got * 100 / total) if total else 0
            sys.stdout.write(
                "[#dlp001 %.1fMiB/%.1fMiB(%d%%) CN:16 DL:27.2MiB ETA:1s]\n"
                % (got / 1048576.0, total / 1048576.0, pct)
            )
            sys.stdout.flush()
            if delay:
                time.sleep(delay)
except Exception as e:
    sys.stderr.write("aria2 stub: read error %s\n" % e)
    sys.exit(7)
resp.close()
if total and got != total:
    # Real aria2 treats a short body as an incomplete download (non-zero).
    sys.exit(1)
sys.stdout.write("[#dlp001 100.0MiB/100.0MiB(100%) CN:16 DL:0B ETA:0s]\n")
sys.stdout.flush()
sys.exit(0)
'''

_ARIA2_CS_STUB = r'''
using System;
using System.Globalization;
using System.IO;
using System.Net;
using System.Text;
using System.Threading;

class Aria2Stub {
    static int Main(string[] args) {
        string dir = null, output = null, url = null;
        foreach (var a in args) {
            if (a.StartsWith("--dir=")) dir = a.Substring(6);
            else if (a.StartsWith("--out=")) output = a.Substring(6);
            else if (a.StartsWith("http://") || a.StartsWith("https://")) url = a;
        }
        string rec = Environment.GetEnvironmentVariable("DLP_ARIA2_RECORD");
        if (!string.IsNullOrEmpty(rec)) {
            var sb = new StringBuilder();
            sb.Append("INVOKE\n");
            foreach (var a in args) sb.Append(a).Append('\n');
            sb.Append("END\n");
            File.AppendAllText(rec, sb.ToString(), new UTF8Encoding(false));
        }
        string mode = Environment.GetEnvironmentVariable("DLP_ARIA2_MODE");
        if (string.IsNullOrEmpty(mode)) mode = "ok";
        if (dir == null || output == null || url == null) {
            Console.Error.WriteLine("aria2 stub: missing --dir/--out/url");
            return 28;
        }
        string path = Path.Combine(dir, output);
        string capture = Environment.GetEnvironmentVariable("DLP_ARIA2_CAPTURE_PREEXIST");
        if (!string.IsNullOrEmpty(capture)) {
            bool oe = File.Exists(path);
            bool ce = File.Exists(path + ".aria2");
            File.WriteAllText(capture, "{\"output_exists\":" + (oe ? "true" : "false")
                + ",\"control_exists\":" + (ce ? "true" : "false") + "}",
                new UTF8Encoding(false));
        }
        if (mode == "fail") {
            Console.WriteLine("[#dlp001 0B/0B(0%) CN:1 DL:0B]");
            Console.Out.Flush();
            return 23;
        }
        if (mode == "http404") {
            return 3;
        }
        int delayMs = mode == "slow" ? 250 : 0;
        HttpWebRequest req;
        try {
            req = (HttpWebRequest)WebRequest.Create(url);
        } catch (Exception) {
            Console.Error.WriteLine("aria2 stub: bad url");
            return 28;
        }
        req.UserAgent = "aria2/1.37.0";
        req.Timeout = 15000;
        req.ReadWriteTimeout = 15000;
        req.KeepAlive = false;
        HttpWebResponse resp = null;
        try {
            resp = (HttpWebResponse)req.GetResponse();
        } catch (WebException) {
            Console.Error.WriteLine("aria2 stub: http error");
            return 3;
        }
        long total = resp.ContentLength;
        long got = 0;
        try {
            using (Stream rs = resp.GetResponseStream())
            using (FileStream fs = new FileStream(path, FileMode.Create, FileAccess.Write)) {
                byte[] buf = new byte[65536];
                Console.WriteLine("[dlp-stub] warming up 0%");
                Console.Out.Flush();
                int n;
                while ((n = rs.Read(buf, 0, buf.Length)) > 0) {
                    fs.Write(buf, 0, n);
                    fs.Flush();
                    got += n;
                    int pct = total > 0 ? (int)(got * 100 / total) : 0;
                    Console.WriteLine(string.Format(CultureInfo.InvariantCulture,
                        "[#dlp001 {0:0.0}MiB/{1:0.0}MiB({2}%) CN:16 DL:27.2MiB ETA:1s]",
                        got / 1048576.0, total / 1048576.0, pct));
                    Console.Out.Flush();
                    if (delayMs > 0) Thread.Sleep(delayMs);
                }
            }
        } catch (Exception) {
            Console.Error.WriteLine("aria2 stub: read error");
            return 7;
        }
        resp.Close();
        if (total > 0 && got != total) {
            return 1;
        }
        Console.WriteLine("[#dlp001 100.0MiB/100.0MiB(100%) CN:16 DL:0B ETA:0s]");
        Console.Out.Flush();
        return 0;
    }
}
'''


def _find_csc():
    candidates = [
        os.environ.get("DLP_CSC"),
        r"C:\Windows\Microsoft.NET\Framework64\v4.0.30319\csc.exe",
        r"C:\Windows\Microsoft.NET\Framework\v4.0.30319\csc.exe",
    ]
    for c in candidates:
        if c and os.path.isfile(c):
            return c
    return None


def install_aria2_stub(bin_dir=None):
    """Create an ``aria2c`` executable double inside ``bin_dir``.

    Returns ``(bin_dir, path)`` or ``(None, None)`` when this platform has no
    way to build the double (the caller must then skip explicitly as
    unverified, never silently pass).
    """
    bin_dir = Path(bin_dir) if bin_dir else Path(tempfile.mkdtemp(prefix="dlp_aria2_"))
    bin_dir.mkdir(parents=True, exist_ok=True)
    if IS_POSIX:
        target = bin_dir / "aria2c"
        target.write_text(_ARIA2_PY_STUB, encoding="utf-8")
        target.chmod(0o755)
        return str(bin_dir), str(target)
    csc = _find_csc()
    if not csc:
        return None, None
    source_hash = hashlib.sha256(_ARIA2_CS_STUB.encode("utf-8")).hexdigest()[:12]
    cache_dir = Path(tempfile.gettempdir()) / ("dlp_aria2_stub_" + source_hash)
    cache_dir.mkdir(parents=True, exist_ok=True)
    exe = cache_dir / "aria2c.exe"
    if not exe.exists():
        src = cache_dir / "stub.cs"
        src.write_text(_ARIA2_CS_STUB, encoding="utf-8")
        tmp_exe = cache_dir / ("aria2c_%d.exe" % os.getpid())
        proc = subprocess.run(
            [csc, "/nologo", "/optimize+", "/out:" + str(tmp_exe), str(src)],
            capture_output=True, text=True, timeout=60,
        )
        if proc.returncode != 0 or not tmp_exe.exists():
            return None, None
        try:
            os.replace(str(tmp_exe), str(exe))
        except OSError:
            pass
    wrapper = bin_dir / "aria2c.exe"
    shutil.copyfile(str(exe), str(wrapper))
    return str(bin_dir), str(wrapper)


class PathEnv:
    """Prepend a directory to PATH for the duration of a block."""

    def __init__(self, bin_dir):
        self.bin_dir = str(bin_dir)
        self._old = ""

    def __enter__(self):
        self._old = os.environ.get("PATH", "")
        os.environ["PATH"] = self.bin_dir + os.pathsep + self._old
        return self

    def __exit__(self, *exc):
        os.environ["PATH"] = self._old or ""
        return False


def wait_until(predicate, timeout=10.0, interval=0.02, message="condition"):
    """Bounded condition wait; raises AssertionError with context on timeout."""
    deadline = time.monotonic() + timeout
    last_exc = None
    while time.monotonic() < deadline:
        try:
            result = predicate()
        except Exception as exc:  # predicate may race with a worker thread
            last_exc = exc
            result = False
        if result:
            return result
        time.sleep(interval)
    raise AssertionError("timed out after %.1fs waiting for %s%s" % (
        timeout, message, "" if last_exc is None else " (last error: %r)" % (last_exc,)))
