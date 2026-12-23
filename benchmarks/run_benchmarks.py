#!/usr/bin/env python3
"""D23 sequential benchmark: sealed Python v1.2.19 (a422a06) vs Rust main.

Runs both implementations on the same runner, in isolated temporary
directories and on loopback ephemeral ports, with no secrets, no cloud calls
and no NAS/system-service access. It writes JSON + Markdown under
``--output-dir`` and appends the Markdown to ``GITHUB_STEP_SUMMARY`` when that
environment variable is set.

Measured items:
  1. cold start until HTTP ready (repeated, alternating order, median);
  2. idle RSS after ready and sampled RSS under loopback HTTP concurrency;
  3. MD5/GCID/CID hash throughput on one deterministic 64 MiB file;
  4. loopback HTTP download queue: explicitly N/A (not drivable offline);
  5. CLI --help latency and distribution footprint reference.

The hash comparison uses the legacy ``guangyapan/hash_utils.py`` from the
read-only a422a06 export and a benchmark-only Rust helper
(``benchmarks/hash_bench.rs``) that calls only the public
``guangyapan_hash`` library API. No production semantics are modified.
"""

import argparse
import concurrent.futures
import contextlib
import datetime as dt
import hashlib
import http.client
import io
import json
import os
import pathlib
import platform
import re
import socket
import statistics
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import traceback
from collections.abc import Sequence

REPO_ROOT = pathlib.Path(__file__).resolve().parents[1]
DEFAULT_LEGACY_COMMIT = "a422a06"
HASH_OPS = ("all", "gcid_cid", "md5")
LOAD_CONDITIONS = ((1, 20), (4, 40), (8, 80))
LOAD_PATHS = ("/api/web-auth/status", "/api/settings", "/api/transfers")
READY_PATH = "/api/web-auth/status"
HASH_SEED = "gyp-d23-bench-v1"


def utc_now() -> str:
    return dt.datetime.now(dt.UTC).isoformat(timespec="seconds")


def env_lookup(name: str) -> str | None:
    return os.environ.get(name)


def exe_name(name: str) -> str:
    return name + ".exe" if os.name == "nt" else name


def git_output(repo: pathlib.Path, args: list[str]) -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo), *args],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    return proc.stdout.strip()


def command_version(cmd: list[str]) -> str | None:
    try:
        proc = subprocess.run(
            cmd, capture_output=True, text=True, timeout=15, check=False
        )
    except (OSError, subprocess.TimeoutExpired):
        return None
    if proc.returncode != 0:
        return None
    text = (proc.stdout or proc.stderr).strip()
    return text or None


def manifest_version(root: pathlib.Path) -> str | None:
    path = root / "manifest"
    if not path.is_file():
        return None
    with contextlib.suppress(OSError):
        text = path.read_text(encoding="utf-8", errors="replace")
        match = re.search(r'^version="([^"]+)"', text, re.MULTILINE)
        if match:
            return match.group(1)
    return None


def cargo_package_version(repo: pathlib.Path) -> str | None:
    path = repo / "Cargo.toml"
    if not path.is_file():
        return None
    with contextlib.suppress(OSError):
        text = path.read_text(encoding="utf-8", errors="replace")
        match = re.search(r'^version\s*=\s*"([^"]+)"', text, re.MULTILINE)
        if match:
            return match.group(1)
    return None


def proc_cpu_model() -> str | None:
    cpuinfo = pathlib.Path("/proc/cpuinfo")
    if cpuinfo.is_file():
        with contextlib.suppress(OSError):
            for line in cpuinfo.read_text(encoding="utf-8", errors="replace").splitlines():
                if line.lower().startswith("model name"):
                    _, _, value = line.partition(":")
                    if value.strip():
                        return value.strip()
    value = platform.processor()
    return value or None


def proc_memory_total_bytes() -> int | None:
    meminfo = pathlib.Path("/proc/meminfo")
    if not meminfo.is_file():
        return None
    with contextlib.suppress(OSError):
        for line in meminfo.read_text(encoding="utf-8", errors="replace").splitlines():
            if line.startswith("MemTotal:"):
                parts = line.split()
                if len(parts) >= 2:
                    return int(parts[1]) * 1024
    return None


def rss_supported() -> bool:
    return os.name == "posix" and pathlib.Path("/proc/self/status").is_file()


def read_rss_bytes(pid: int) -> int | None:
    try:
        with open(f"/proc/{pid}/status", encoding="utf-8", errors="replace") as stream:
            for line in stream:
                if line.startswith("VmRSS:"):
                    parts = line.split()
                    if len(parts) >= 2:
                        return int(parts[1]) * 1024
    except (OSError, ValueError):
        return None
    return None


class RssSampler:
    def __init__(self, pid: int, interval: float = 0.01):
        self.pid = pid
        self.interval = interval
        self.samples: list[int] = []
        self._stop = threading.Event()
        self._thread: threading.Thread | None = None

    def start(self) -> None:
        if not rss_supported():
            return
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def _run(self) -> None:
        while not self._stop.is_set():
            value = read_rss_bytes(self.pid)
            if value is not None:
                self.samples.append(value)
            self._stop.wait(self.interval)

    def stop(self) -> list[int]:
        self._stop.set()
        if self._thread is not None:
            self._thread.join(timeout=1.0)
        return list(self.samples)


def summarize(
    values: Sequence[float | int], digits: int = 6, integer: bool = False
) -> dict:
    if not values:
        return {
            "count": 0,
            "median": None,
            "min": None,
            "max": None,
            "stdev": None,
            "relative_spread": None,
            "samples": [],
        }
    numeric = [float(value) for value in values]
    median = statistics.median(numeric)
    stdev = statistics.stdev(numeric) if len(numeric) > 1 else 0.0
    spread = (max(numeric) - min(numeric)) / median if median else None

    def shape(value: float):
        if integer:
            return round(value)
        return round(value, digits)

    return {
        "count": len(numeric),
        "median": shape(median),
        "min": shape(min(numeric)),
        "max": shape(max(numeric)),
        "stdev": shape(stdev),
        "relative_spread": round(spread, 4) if spread is not None else None,
        "samples": [shape(value) for value in numeric],
    }


def collect_environment(args, legacy_root_meta: dict) -> dict:
    repo = args.repo
    return {
        "runner": {
            "os": os.environ.get("RUNNER_OS"),
            "arch": os.environ.get("RUNNER_ARCH"),
            "image_os": env_lookup("ImageOS"),
            "image_version": env_lookup("ImageVersion"),
            "workflow": os.environ.get("GITHUB_WORKFLOW"),
            "job": os.environ.get("GITHUB_JOB"),
            "run_id": os.environ.get("GITHUB_RUN_ID"),
        },
        "platform": platform.platform(),
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "processor": platform.processor() or None,
        "cpu_model": proc_cpu_model(),
        "cpu_count": os.cpu_count(),
        "memory_total_bytes": proc_memory_total_bytes(),
        "python_version": platform.python_version(),
        "python_executable": sys.executable,
        "rustc_version": command_version(["rustc", "--version"]),
        "cargo_version": command_version(["cargo", "--version"]),
        "git_head": git_output(repo, ["rev-parse", "HEAD"]),
        "git_branch": git_output(repo, ["rev-parse", "--abbrev-ref", "HEAD"]),
        "legacy_commit": args.legacy_commit,
        "legacy_export": legacy_root_meta,
        "legacy_manifest_version": legacy_root_meta.get("manifest_version"),
        "rust_manifest_version": manifest_version(repo),
        "rust_crate_version": cargo_package_version(repo),
        "rss_measurement": (
            "Linux /proc/<pid>/status VmRSS"
            if rss_supported()
            else "N/A: /proc VmRSS is unavailable on this OS"
        ),
    }


def parse_args() -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="D23 legacy vs Rust sequential benchmark")
    parser.add_argument("--repo", default=str(REPO_ROOT))
    parser.add_argument("--legacy-commit", default=DEFAULT_LEGACY_COMMIT)
    parser.add_argument("--legacy-root", default=None)
    parser.add_argument("--rust-bin", default=str(REPO_ROOT / "target" / "release" / exe_name("guangyapan-rs")))
    parser.add_argument(
        "--rust-hash-bench",
        default=str(REPO_ROOT / "target" / "release" / exe_name("hash_bench")),
    )
    parser.add_argument("--output-dir", default=str(REPO_ROOT / "benchmark-results"))
    parser.add_argument("--hash-mib", type=int, default=64)
    parser.add_argument("--hash-repeats", type=int, default=5)
    parser.add_argument("--hash-warmup", type=int, default=1)
    parser.add_argument("--cold-start-repeats", type=int, default=5)
    parser.add_argument("--load-repeats", type=int, default=3)
    parser.add_argument("--cli-repeats", type=int, default=5)
    parser.add_argument("--server-timeout", type=float, default=30.0)
    args = parser.parse_args()
    for name in (
        "hash_mib",
        "hash_repeats",
        "cold_start_repeats",
        "load_repeats",
        "cli_repeats",
    ):
        if getattr(args, name) < 1:
            parser.error(f"--{name.replace('_', '-')} must be >= 1")
    if args.hash_warmup < 0:
        parser.error("--hash-warmup must be >= 0")
    if args.server_timeout <= 0:
        parser.error("--server-timeout must be > 0")
    args.repo = pathlib.Path(args.repo).resolve()
    args.output_dir = pathlib.Path(args.output_dir).resolve()
    args.rust_bin = pathlib.Path(args.rust_bin).resolve()
    args.rust_hash_bench = pathlib.Path(args.rust_hash_bench).resolve()
    if args.legacy_root:
        args.legacy_root = pathlib.Path(args.legacy_root).resolve()
    return args


def require_file(path: pathlib.Path, label: str) -> None:
    if not path.is_file():
        raise RuntimeError(f"{label} not found: {path}")


def set_tree_read_only(root: pathlib.Path) -> bool:
    if os.name != "posix":
        return False
    for dirpath, dirnames, filenames in os.walk(root, topdown=False):
        for name in filenames:
            path = pathlib.Path(dirpath) / name
            with contextlib.suppress(OSError):
                path.chmod(path.stat().st_mode & ~0o222)
        for name in dirnames:
            path = pathlib.Path(dirpath) / name
            with contextlib.suppress(OSError):
                path.chmod(path.stat().st_mode & ~0o222)
    with contextlib.suppress(OSError):
        root.chmod(root.stat().st_mode & ~0o222)
    return True


def restore_tree_permissions(root: pathlib.Path) -> None:
    if os.name != "posix" or not root.exists():
        return
    for dirpath, _dirnames, filenames in os.walk(root, topdown=True):
        with contextlib.suppress(OSError):
            pathlib.Path(dirpath).chmod(0o755)
        for name in filenames:
            path = pathlib.Path(dirpath) / name
            with contextlib.suppress(OSError):
                path.chmod(0o644)


def export_legacy(repo: pathlib.Path, commit: str, destination: pathlib.Path) -> None:
    check = subprocess.run(
        ["git", "-C", str(repo), "cat-file", "-e", f"{commit}^{{commit}}"],
        capture_output=True,
        timeout=30,
        check=False,
    )
    if check.returncode != 0:
        raise RuntimeError(
            f"sealed legacy commit {commit} is not available in {repo}; "
            "checkout with full history (fetch-depth: 0)"
        )
    archive = subprocess.run(
        ["git", "-C", str(repo), "archive", "--format=tar", commit],
        capture_output=True,
        timeout=180,
        check=False,
    )
    if archive.returncode != 0:
        raise RuntimeError(
            "git archive failed: " + archive.stderr.decode("utf-8", "replace")
        )
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(archive.stdout), mode="r:") as tar:
        tar.extractall(destination, filter="data")


def tree_size(root: pathlib.Path) -> dict:
    files = 0
    total = 0
    for path in root.rglob("*"):
        if path.is_file():
            files += 1
            total += path.stat().st_size
    return {"files": files, "bytes": total}


def build_hash_file(path: pathlib.Path, size_bytes: int, seed: str) -> str:
    path.parent.mkdir(parents=True, exist_ok=True)
    digest = hashlib.sha256()
    produced = 0
    index = 0
    try:
        with open(path, "wb") as stream:
            while produced < size_bytes:
                length = min(1024 * 1024, size_bytes - produced)
                chunk = hashlib.shake_256(f"{seed}:{index}".encode()).digest(length)
                stream.write(chunk)
                digest.update(chunk)
                produced += length
                index += 1
    except OSError as exc:
        raise RuntimeError(f"failed to build hash input {path}: {exc}") from exc
    return digest.hexdigest()


def base_env(extra: dict[str, str]) -> dict[str, str]:
    env = os.environ.copy()
    for key in (
        "HTTP_PROXY",
        "HTTPS_PROXY",
        "ALL_PROXY",
        "http_proxy",
        "https_proxy",
        "all_proxy",
    ):
        env.pop(key, None)
    env.update(
        {
            "PYTHONDONTWRITEBYTECODE": "1",
            "PYTHONNOUSERSITE": "1",
            "PYTHONIOENCODING": "utf-8",
            "PYTHONUTF8": "1",
            "NO_PROXY": "127.0.0.1,localhost,::1",
            "no_proxy": "127.0.0.1,localhost,::1",
            # D61: benchmark servers run on ephemeral loopback ports; keep the
            # Rust binary off LAN interfaces on Windows to avoid firewall
            # prompts.  Callers can still override BIND_ADDR via `extra`.
            "BIND_ADDR": "127.0.0.1",
        }
    )
    env.update(extra)
    return env


def write_server_config(run_dir: pathlib.Path) -> tuple[pathlib.Path, dict]:
    download_dir = run_dir / "downloads"
    strm_dir = run_dir / "strm"
    download_dir.mkdir(parents=True, exist_ok=True)
    strm_dir.mkdir(parents=True, exist_ok=True)
    config = {
        "access_token": "",
        "refresh_token": "",
        "sub": "",
        "expires_at": 0,
        "download_dir": download_dir.resolve().as_posix(),
        "port": 8998,
        "use_aria2": False,
        "max_concurrent_downloads": 3,
        "max_concurrent_uploads": 2,
        "file_page_size": 20,
        "download_limit_kbps": 0,
        "upload_limit_kbps": 0,
        "web_password_hash": "",
        "web_session_secret": "0" * 64,
        "strm_config": {
            "enabled": False,
            "base_url": "http://127.0.0.1:8998",
            "output_dir": strm_dir.resolve().as_posix(),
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
        "integration": {"enabled": False, "allowed_roots": []},
    }
    config_path = run_dir / "config.json"
    config_path.write_text(
        json.dumps(config, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    return config_path, config


def allocate_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as sock:
        sock.bind(("127.0.0.1", 0))
        return int(sock.getsockname()[1])


def http_get(port: int, path: str, timeout: float = 5.0) -> tuple[int, bytes]:
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=timeout)
    try:
        connection.request("GET", path, headers={"Connection": "close"})
        response = connection.getresponse()
        body = response.read()
        return response.status, body
    finally:
        connection.close()


class ServerProcess:
    def __init__(
        self,
        kind: str,
        process: subprocess.Popen,
        port: int,
        ready_seconds: float,
        config_path: pathlib.Path,
        run_dir: pathlib.Path,
        log_path: pathlib.Path,
    ):
        self.kind = kind
        self.process = process
        self.port = port
        self.ready_seconds = ready_seconds
        self.config_path = config_path
        self.run_dir = run_dir
        self.log_path = log_path

    @property
    def pid(self) -> int:
        return int(self.process.pid)

    def terminate(self) -> None:
        if self.process.poll() is None:
            self.process.terminate()
            try:
                self.process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.process.kill()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    self.process.wait(timeout=5)


def tail_text(path: pathlib.Path, limit: int = 2000) -> str:
    with contextlib.suppress(OSError):
        text = path.read_text(encoding="utf-8", errors="replace")
        return text[-limit:]
    return ""


def wait_ready(
    process: subprocess.Popen, port: int, started_at: float, timeout: float
) -> float:
    deadline = started_at + timeout
    last_error = "no probe attempted"
    while True:
        now = time.perf_counter()
        if now > deadline:
            raise TimeoutError(
                f"HTTP readiness timed out after {timeout:.1f}s ({last_error})"
            )
        return_code = process.poll()
        if return_code is not None:
            raise RuntimeError(f"server exited before HTTP ready (code {return_code})")
        remaining = max(0.05, min(0.25, deadline - now))
        try:
            status, body = http_get(port, READY_PATH, timeout=remaining)
            if status == 200:
                payload = json.loads(body.decode("utf-8"))
                if payload.get("enabled") is False and payload.get("authenticated") is True:
                    return time.perf_counter() - started_at
                last_error = f"unexpected readiness payload: {payload!r}"
            else:
                last_error = f"HTTP {status}"
        except Exception as exc:  # noqa: BLE001 - connection refused while starting
            last_error = f"{type(exc).__name__}: {exc}"
        time.sleep(0.002)


def start_server(
    kind: str,
    args: argparse.Namespace,
    legacy_root: pathlib.Path,
    work_root: pathlib.Path,
    seq: int,
) -> ServerProcess:
    last_error = None
    for attempt in range(3):
        run_dir = work_root / "server-runs" / f"{kind}-{seq}-{attempt}"
        run_dir.mkdir(parents=True, exist_ok=True)
        config_path, _ = write_server_config(run_dir)
        log_dir = work_root / "server-logs"
        log_dir.mkdir(parents=True, exist_ok=True)
        log_path = log_dir / f"{kind}-{seq}-{attempt}.log"
        port = allocate_port()
        env = base_env(
            {
                "TRIM_PKGVAR": str(run_dir),
                "CONFIG_PATH": str(config_path),
                "HOME": str(run_dir),
                "USERPROFILE": str(run_dir),
            }
        )
        if kind == "legacy":
            command = [
                sys.executable,
                str(legacy_root / "cli.py"),
                "server",
                "-p",
                str(port),
                "-c",
                str(config_path),
            ]
        elif kind == "rust":
            command = [
                str(args.rust_bin),
                "server",
                "-p",
                str(port),
                "-c",
                str(config_path),
            ]
        else:
            raise ValueError(f"unknown server kind: {kind}")

        try:
            with open(log_path, "wb") as log_stream:
                started_at = time.perf_counter()
                process = subprocess.Popen(
                    command,
                    cwd=str(run_dir),
                    env=env,
                    stdout=log_stream,
                    stderr=subprocess.STDOUT,
                )
        except OSError as exc:
            last_error = f"{kind} attempt {attempt + 1} launch failed: {exc}"
            continue
        try:
            ready_seconds = wait_ready(
                process, port, started_at, timeout=args.server_timeout
            )
            return ServerProcess(
                kind, process, port, ready_seconds, config_path, run_dir, log_path
            )
        except Exception as exc:  # noqa: BLE001 - aggregated with server log tail
            if process.poll() is None:
                process.terminate()
                with contextlib.suppress(subprocess.TimeoutExpired):
                    process.wait(timeout=5)
                if process.poll() is None:
                    process.kill()
                    with contextlib.suppress(subprocess.TimeoutExpired):
                        process.wait(timeout=5)
            last_error = (
                f"{kind} attempt {attempt + 1} failed: {exc}\n"
                f"log ({log_path}):\n{tail_text(log_path)}"
            )
    raise RuntimeError(last_error or f"{kind} server failed to start")


def benchmark_cold_start(
    args: argparse.Namespace,
    legacy_root: pathlib.Path,
    work_root: pathlib.Path,
) -> dict:
    times: dict[str, list[float]] = {"legacy": [], "rust": []}
    rss_values: dict[str, list[int]] = {"legacy": [], "rust": []}
    for repeat in range(args.cold_start_repeats):
        order = ("legacy", "rust") if repeat % 2 == 0 else ("rust", "legacy")
        for kind in order:
            server = start_server(
                kind, args, legacy_root, work_root, seq=1000 + repeat * 2
            )
            try:
                times[kind].append(server.ready_seconds)
                rss = read_rss_bytes(server.pid)
                if rss is not None:
                    rss_values[kind].append(rss)
            finally:
                server.terminate()
    measured = {
        kind: {
            **summarize(times[kind], digits=6),
            "rss_at_ready_bytes": summarize(rss_values[kind], integer=True)
            if rss_values[kind]
            else None,
        }
        for kind in ("legacy", "rust")
    }
    result = {
        "unit": "seconds",
        "method": (
            "time.perf_counter() from just before Popen until GET /api/web-auth/status "
            "returns HTTP 200 with {\"enabled\": false, \"authenticated\": true}; "
            "fresh isolated config per run, loopback ephemeral port, 2 ms poll interval, "
            "alternating legacy/rust order across repeats; process terminated after each run"
        ),
        "repeats": args.cold_start_repeats,
        "legacy": measured["legacy"],
        "rust": measured["rust"],
    }
    legacy_median = measured["legacy"]["median"]
    rust_median = measured["rust"]["median"]
    if legacy_median and rust_median:
        result["rust_over_legacy_median_ratio"] = round(
            rust_median / legacy_median, 4
        )
    return result


def load_round(
    port: int, pid: int, concurrency: int, tasks: int
) -> tuple[float, int, list[int]]:
    sampler = RssSampler(pid)
    sampler.start()
    started = time.perf_counter()
    try:

        def one(index: int) -> int:
            path = LOAD_PATHS[index % len(LOAD_PATHS)]
            status, body = http_get(port, path, timeout=10.0)
            if status != 200:
                raise RuntimeError(f"GET {path} returned HTTP {status}")
            return len(body)

        with concurrent.futures.ThreadPoolExecutor(max_workers=concurrency) as pool:
            sizes = list(pool.map(one, range(tasks)))
        elapsed = time.perf_counter() - started
    finally:
        rss_samples = sampler.stop()
    return elapsed, sum(sizes), rss_samples


def benchmark_http_load(
    args: argparse.Namespace,
    legacy_root: pathlib.Path,
    work_root: pathlib.Path,
) -> dict:
    result: dict[str, dict] = {}
    for kind_index, kind in enumerate(("legacy", "rust")):
        server = start_server(kind, args, legacy_root, work_root, seq=2000 + kind_index)
        try:
            time.sleep(0.3)
            idle_samples: list[int] = []
            for _ in range(5):
                value = read_rss_bytes(server.pid)
                if value is not None:
                    idle_samples.append(value)
                time.sleep(0.1)
            for path in LOAD_PATHS:
                status, _ = http_get(server.port, path, timeout=5.0)
                if status != 200:
                    raise RuntimeError(f"{kind} warmup GET {path} returned HTTP {status}")
            conditions = []
            for concurrency, tasks in LOAD_CONDITIONS:
                rounds = []
                for _round in range(args.load_repeats):
                    elapsed, bytes_read, rss_samples = load_round(
                        server.port, server.pid, concurrency, tasks
                    )
                    rounds.append(
                        {
                            "elapsed_seconds": round(elapsed, 6),
                            "requests": tasks,
                            "throughput_rps": round(tasks / elapsed, 3),
                            "bytes_read": bytes_read,
                            "peak_rss_bytes": max(rss_samples) if rss_samples else None,
                            "median_rss_bytes": round(statistics.median(rss_samples))
                            if rss_samples
                            else None,
                            "rss_samples_count": len(rss_samples),
                        }
                    )
                throughputs = [item["throughput_rps"] for item in rounds]
                peaks = [
                    item["peak_rss_bytes"]
                    for item in rounds
                    if item["peak_rss_bytes"] is not None
                ]
                conditions.append(
                    {
                        "concurrency": concurrency,
                        "tasks": tasks,
                        "paths": list(LOAD_PATHS),
                        "rounds": rounds,
                        "median_throughput_rps": round(statistics.median(throughputs), 3),
                        "median_elapsed_seconds": round(
                            statistics.median(
                                [item["elapsed_seconds"] for item in rounds]
                            ),
                            6,
                        ),
                        "peak_rss_bytes_median": round(statistics.median(peaks))
                        if peaks
                        else None,
                        "peak_rss_bytes_max": max(peaks) if peaks else None,
                    }
                )
            result[kind] = {
                "idle_rss_bytes": summarize(idle_samples, integer=True)
                if idle_samples
                else {
                    "count": 0,
                    "median": None,
                    "note": "N/A: /proc VmRSS unavailable on this OS",
                },
                "rss_note": None
                if rss_supported()
                else "N/A: sampled RSS requires Linux /proc VmRSS",
                "conditions": conditions,
            }
        finally:
            server.terminate()
    return {
        "method": (
            "after ready and 0.3 s settle, idle VmRSS sampled 5 times 0.1 s apart; "
            "then 3 warmup GETs, followed by repeated concurrent GET rounds over "
            f"{', '.join(LOAD_PATHS)} using fresh HTTP/1.1 connections per request "
            "(client and server in the same runner); VmRSS sampled every 10 ms during each round"
        ),
        "load_repeats": args.load_repeats,
        "legacy": result["legacy"],
        "rust": result["rust"],
    }


def run_json_command(
    command: list[str],
    cwd: pathlib.Path,
    env: dict[str, str],
    label: str,
    timeout: float = 900.0,
) -> dict:
    proc = subprocess.run(
        command,
        cwd=str(cwd),
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"{label} failed (code {proc.returncode}): {proc.stderr.strip()[-2000:]}"
        )
    try:
        return json.loads(proc.stdout.strip())
    except json.JSONDecodeError as exc:
        raise RuntimeError(
            f"{label} did not return JSON: stdout={proc.stdout!r} stderr={proc.stderr!r}"
        ) from exc


def benchmark_hash(
    args: argparse.Namespace, legacy_root: pathlib.Path, work_root: pathlib.Path
) -> dict:
    size_bytes = args.hash_mib * 1024 * 1024
    file_path = work_root / "data" / f"deterministic_{args.hash_mib}MiB.bin"
    file_sha256 = build_hash_file(file_path, size_bytes, HASH_SEED)
    hash_env = base_env(
        {
            "TRIM_PKGVAR": str(work_root),
            "HOME": str(work_root),
            "USERPROFILE": str(work_root),
        }
    )
    ops_result: dict[str, dict] = {}
    for op in HASH_OPS:
        legacy_cmd = [
            sys.executable,
            str(REPO_ROOT / "benchmarks" / "hash_workload.py"),
            "--legacy-root",
            str(legacy_root),
            "--op",
            op,
            "--path",
            str(file_path),
            "--repeats",
            str(args.hash_repeats),
            "--warmup",
            str(args.hash_warmup),
        ]
        rust_cmd = [
            str(args.rust_hash_bench),
            "--op",
            op,
            "--path",
            str(file_path),
            "--repeats",
            str(args.hash_repeats),
            "--warmup",
            str(args.hash_warmup),
        ]
        legacy_output = run_json_command(
            legacy_cmd, work_root, hash_env, f"legacy hash workload ({op})"
        )
        rust_output = run_json_command(
            rust_cmd, work_root, hash_env, f"Rust hash helper ({op})"
        )
        if len(legacy_output.get("samples_seconds", [])) != args.hash_repeats:
            raise RuntimeError(f"legacy hash workload returned wrong sample count for {op}")
        if len(rust_output.get("samples_seconds", [])) != args.hash_repeats:
            raise RuntimeError(f"Rust hash helper returned wrong sample count for {op}")
        legacy_result = legacy_output.get("result")
        rust_result = rust_output.get("result")
        hash_match = legacy_result == rust_result
        if not hash_match:
            raise RuntimeError(
                f"hash mismatch for op={op}: legacy={legacy_result!r} rust={rust_result!r}"
            )
        legacy_stats = summarize(legacy_output["samples_seconds"], digits=6)
        rust_stats = summarize(rust_output["samples_seconds"], digits=6)
        legacy_median = legacy_stats["median"]
        rust_median = rust_stats["median"]
        ops_result[op] = {
            "legacy": {
                **legacy_stats,
                "median_seconds": legacy_median,
                "throughput_mib_s": round(size_bytes / legacy_median / 1048576, 3)
                if legacy_median
                else None,
                "module_file": legacy_output.get("module_file"),
                "result": legacy_result,
            },
            "rust": {
                **rust_stats,
                "median_seconds": rust_median,
                "throughput_mib_s": round(size_bytes / rust_median / 1048576, 3)
                if rust_median
                else None,
                "result": rust_result,
            },
            "hash_match": hash_match,
            "speedup_legacy_over_rust": round(legacy_median / rust_median, 3)
            if legacy_median and rust_median
            else None,
        }
    return {
        "method": (
            "one deterministic pseudo-random file (SHAKE-256 seed chunks); "
            "each process performs warmup iterations then times only the hash call with "
            "perf_counter / Instant; reports median and spread; legacy runs from the "
            "read-only a422a06 export, Rust calls only the public guangyapan_hash API "
            "through benchmarks/hash_bench.rs; page cache is warm for both"
        ),
        "file": {
            "size_bytes": size_bytes,
            "size_mib": args.hash_mib,
            "sha256": file_sha256,
            "seed": HASH_SEED,
            "repeats": args.hash_repeats,
            "warmup": args.hash_warmup,
        },
        "ops": ops_result,
    }


def benchmark_cli_help(
    args: argparse.Namespace, legacy_root: pathlib.Path, work_root: pathlib.Path
) -> dict:
    env = base_env(
        {
            "TRIM_PKGVAR": str(work_root),
            "HOME": str(work_root),
            "USERPROFILE": str(work_root),
        }
    )
    commands = {
        "legacy": [sys.executable, str(legacy_root / "cli.py"), "--help"],
        "rust": [str(args.rust_bin), "--help"],
    }
    samples: dict[str, list[float]] = {"legacy": [], "rust": []}
    output_bytes: dict[str, int] = {}
    for repeat in range(args.cli_repeats):
        order = ("legacy", "rust") if repeat % 2 == 0 else ("rust", "legacy")
        for kind in order:
            started = time.perf_counter()
            proc = subprocess.run(
                commands[kind],
                cwd=str(work_root),
                env=env,
                capture_output=True,
                timeout=30,
                check=False,
            )
            elapsed = time.perf_counter() - started
            if proc.returncode != 0:
                raise RuntimeError(
                    f"{kind} --help failed (code {proc.returncode}): "
                    f"{proc.stderr.decode('utf-8', 'replace')[-1000:]}"
                )
            size = len(proc.stdout) + len(proc.stderr)
            if size == 0:
                raise RuntimeError(f"{kind} --help produced no output")
            samples[kind].append(elapsed)
            output_bytes[kind] = size
    return {
        "unit": "seconds",
        "method": (
            "wall-clock subprocess run of `<legacy python> cli.py --help` vs "
            "`<rust binary> --help`, alternating order across repeats; includes "
            "interpreter/binary startup and help rendering"
        ),
        "repeats": args.cli_repeats,
        "legacy": {
            **summarize(samples["legacy"], digits=6),
            "help_output_bytes": output_bytes["legacy"],
        },
        "rust": {
            **summarize(samples["rust"], digits=6),
            "help_output_bytes": output_bytes["rust"],
        },
    }


def benchmark_footprint(
    args: argparse.Namespace, legacy_root: pathlib.Path
) -> dict:
    legacy_tree = tree_size(legacy_root)
    rust_stats = args.rust_bin.stat()
    return {
        "note": (
            "reference only: the legacy number is the read-only git-archive export "
            "tree (tracked sources/assets/tests, no .git); the Rust number is the "
            "standalone release executable; they are not equivalent packaging formats "
            "and no FPK was built by this benchmark"
        ),
        "legacy_export_tree": legacy_tree,
        "rust_release_binary": {
            "path": str(args.rust_bin),
            "bytes": rust_stats.st_size,
        },
    }


def fmt_number(value, digits: int = 3, unit: str = "") -> str:
    if value is None:
        return "N/A"
    if isinstance(value, int) and not isinstance(value, bool):
        return f"{value:,}{unit}"
    return f"{value:.{digits}f}{unit}"


def fmt_bytes(value) -> str:
    if value is None:
        return "N/A"
    return f"{value:,} B ({value / 1048576:.2f} MiB)"


def fmt_seconds(value) -> str:
    if value is None:
        return "N/A"
    return f"{value:.6f}"


def render_markdown(results: dict) -> str:
    lines: list[str] = []
    env = results.get("environment", {})
    runner = env.get("runner", {})
    benchmarks = results.get("benchmarks", {})
    lines.append("# D23 Benchmark: sealed Python v1.2.19 (a422a06) vs Rust main")
    lines.append("")
    lines.append(f"- Generated (UTC): `{results.get('generated_at_utc')}`")
    lines.append(
        f"- Legacy: commit `{env.get('legacy_commit')}`"
        f" (manifest version `{env.get('legacy_manifest_version')}`), "
        f"export mode: `{env.get('legacy_export', {}).get('mode')}`"
    )
    lines.append(
        f"- Rust: commit `{env.get('git_head')}`, manifest version "
        f"`{env.get('rust_manifest_version')}`, crate version "
        f"`{env.get('rust_crate_version')}`"
    )
    lines.append(
        f"- Runner: `{runner.get('os') or 'N/A'}` / `{runner.get('arch') or 'N/A'}` "
        f"(image `{runner.get('image_os') or 'N/A'}` "
        f"`{runner.get('image_version') or 'N/A'}`), `{env.get('platform')}`"
    )
    lines.append(
        f"- CPU: {env.get('cpu_model') or 'N/A'} ({env.get('cpu_count')} logical), "
        f"memory: {fmt_bytes(env.get('memory_total_bytes'))}"
    )
    lines.append(
        f"- Toolchain: Python {env.get('python_version')}, "
        f"{env.get('rustc_version') or 'rustc N/A'}"
    )
    lines.append(
        "- Scope: sequential on the same runner; isolated temp dirs; loopback "
        "ephemeral ports; no cloud/NAS/system-service access."
    )
    if results.get("error"):
        lines.append("")
        lines.append(
            "> Benchmark run failed: "
            f"`{results['error'].get('type')}: {results['error'].get('message')}`"
        )
    lines.append("")

    cold = benchmarks.get("cold_start_to_http_ready")
    if cold:
        lines.append("## 1. Cold start to HTTP ready")
        lines.append("")
        lines.append("| Implementation | Samples | Median (s) | Min (s) | Max (s) | Stdev (s) | RSS at ready median |")
        lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
        for kind, label in (("legacy", "legacy Python a422a06"), ("rust", "Rust main")):
            item = cold[kind]
            rss = item.get("rss_at_ready_bytes") or {}
            lines.append(
                f"| {label} | {item.get('count')} | {fmt_seconds(item.get('median'))} | "
                f"{fmt_seconds(item.get('min'))} | {fmt_seconds(item.get('max'))} | "
                f"{fmt_seconds(item.get('stdev'))} | {fmt_bytes(rss.get('median'))} |"
            )
        if cold.get("rust_over_legacy_median_ratio") is not None:
            lines.append("")
            lines.append(
                f"Median ratio (Rust / legacy): `{cold['rust_over_legacy_median_ratio']:.4f}`"
            )
        lines.append("")

    load = benchmarks.get("http_load_rss_and_throughput")
    if load:
        lines.append("## 2. Idle RSS and loopback HTTP load RSS")
        lines.append("")
        lines.append("| Implementation | Idle RSS median | Idle RSS min | Idle RSS max |")
        lines.append("| --- | ---: | ---: | ---: |")
        for kind, label in (("legacy", "legacy Python a422a06"), ("rust", "Rust main")):
            idle = load[kind].get("idle_rss_bytes") or {}
            lines.append(
                f"| {label} | {fmt_bytes(idle.get('median'))} | "
                f"{fmt_bytes(idle.get('min'))} | {fmt_bytes(idle.get('max'))} |"
            )
        lines.append("")
        lines.append(
            "| Implementation | Concurrency | Tasks | Rounds | Median throughput (req/s) | "
            "Median elapsed (s) | Peak RSS median | Peak RSS max |"
        )
        lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
        for kind, label in (("legacy", "legacy Python a422a06"), ("rust", "Rust main")):
            for condition in load[kind].get("conditions", []):
                lines.append(
                    f"| {label} | {condition['concurrency']} | {condition['tasks']} | "
                    f"{len(condition['rounds'])} | "
                    f"{fmt_number(condition['median_throughput_rps'], 3)} | "
                    f"{fmt_seconds(condition['median_elapsed_seconds'])} | "
                    f"{fmt_bytes(condition['peak_rss_bytes_median'])} | "
                    f"{fmt_bytes(condition['peak_rss_bytes_max'])} |"
                )
        lines.append("")

    hash_result = benchmarks.get("hash_throughput")
    if hash_result:
        lines.append("## 3. MD5/GCID/CID hash throughput")
        lines.append("")
        file_info = hash_result["file"]
        lines.append(
            f"Deterministic file: {file_info['size_mib']} MiB "
            f"({file_info['size_bytes']:,} bytes), SHA-256 `{file_info['sha256']}`, "
            f"repeats `{file_info['repeats']}`, warmup `{file_info['warmup']}`."
        )
        lines.append("")
        lines.append(
            "| Hash op | Implementation | Samples | Median (s) | Throughput (MiB/s) | "
            "Min/Max (s) | Hash match |"
        )
        lines.append("| --- | --- | ---: | ---: | ---: | ---: | --- |")
        op_labels = {
            "all": "all (MD5+GCID+CID)",
            "gcid_cid": "gcid_cid (GCID/CID path)",
            "md5": "md5 (file MD5 only)",
        }
        speedup_lines: list[str] = []
        for op, data in hash_result["ops"].items():
            for kind, label in (("legacy", "legacy Python a422a06"), ("rust", "Rust main")):
                item = data[kind]
                lines.append(
                    f"| {op_labels.get(op, op)} | {label} | {item.get('count')} | "
                    f"{fmt_seconds(item.get('median_seconds'))} | "
                    f"{fmt_number(item.get('throughput_mib_s'), 3)} | "
                    f"{fmt_seconds(item.get('min'))} / {fmt_seconds(item.get('max'))} | "
                    f"{'yes' if data.get('hash_match') else 'NO'} |"
                )
            if data.get("speedup_legacy_over_rust") is not None:
                speedup_lines.append(
                    f"- `{op}` median speedup (legacy time / Rust time): "
                    f"`{data['speedup_legacy_over_rust']:.3f}x`"
                )
        lines.append("")
        lines.extend(speedup_lines)
        lines.append("")

    cli = benchmarks.get("cli_help_latency")
    if cli:
        lines.append("## 4. CLI --help latency")
        lines.append("")
        lines.append("| Implementation | Samples | Median (s) | Min (s) | Max (s) | Stdev (s) | Output bytes |")
        lines.append("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
        for kind, label in (("legacy", "legacy Python a422a06"), ("rust", "Rust main")):
            item = cli[kind]
            lines.append(
                f"| {label} | {item.get('count')} | {fmt_seconds(item.get('median'))} | "
                f"{fmt_seconds(item.get('min'))} | {fmt_seconds(item.get('max'))} | "
                f"{fmt_seconds(item.get('stdev'))} | {item.get('help_output_bytes'):,} |"
            )
        lines.append("")

    footprint = benchmarks.get("footprint")
    if footprint:
        lines.append("## 5. Footprint reference")
        lines.append("")
        lines.append("| Artifact | Size | Files | Note |")
        lines.append("| --- | ---: | ---: | --- |")
        legacy_tree = footprint["legacy_export_tree"]
        rust_binary = footprint["rust_release_binary"]
        lines.append(
            f"| legacy a422a06 export tree | {fmt_bytes(legacy_tree['bytes'])} | "
            f"{legacy_tree['files']} | read-only git archive tree, not an FPK |"
        )
        lines.append(
            f"| Rust release binary | {fmt_bytes(rust_binary['bytes'])} | 1 | "
            "standalone executable, not an FPK |"
        )
        lines.append("")
        lines.append(footprint.get("note", ""))
        lines.append("")

    lines.append("## N/A and limitations (explicitly not measured)")
    lines.append("")
    download_queue = benchmarks.get("download_queue_loopback") or {}
    lines.append(
        "- **Loopback HTTP download queue throughput/peak RSS/completion time: N/A** — "
        + str(download_queue.get("reason", "not measurable offline"))
    )
    lines.append(
        "- The HTTP load above is a **simulated loopback** static/API workload only; "
        "it does not exercise real downloads, cloud signed URLs, fnOS, NAS storage or WAN."
    )
    lines.append(
        "- Hash measurements are CPU hashing on a warm page-cache file in the runner; "
        "real NAS/disk I/O, real cloud transfers and real fnOS service behavior are unverified."
    )
    lines.append(
        "- The Rust hash helper is benchmark-only (`benchmarks/hash_bench.rs`) and calls "
        "the public `guangyapan_hash` library API; no production semantics were changed."
    )
    lines.append(
        "- Numbers are medians over repeated samples with min/max/stdev and sample count "
        "recorded; no single run is treated as a benchmark."
    )
    if not rss_supported():
        lines.append("- RSS fields are N/A on this OS (Linux `/proc` is authoritative in Actions).")
    lines.append("")
    return "\n".join(lines) + "\n"


def write_outputs(results: dict, output_dir: pathlib.Path) -> None:
    output_dir.mkdir(parents=True, exist_ok=True)
    json_path = output_dir / "benchmark.json"
    markdown_path = output_dir / "benchmark.md"
    json_path.write_text(
        json.dumps(results, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )
    markdown = render_markdown(results)
    markdown_path.write_text(markdown, encoding="utf-8", newline="\n")
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        try:
            with open(summary_path, "a", encoding="utf-8", newline="\n") as stream:
                stream.write(markdown)
                if not markdown.endswith("\n"):
                    stream.write("\n")
        except OSError as exc:
            print(f"failed to append GITHUB_STEP_SUMMARY: {exc}", file=sys.stderr)


def main() -> int:
    args = parse_args()
    args.output_dir.mkdir(parents=True, exist_ok=True)
    results: dict = {
        "schema_version": 1,
        "generated_at_utc": utc_now(),
        "approach": (
            "sequential legacy Python (a422a06 read-only export) then/alternating "
            "Rust main on the same runner; isolated temp dirs and loopback ports"
        ),
        "environment": {},
        "benchmarks": {},
    }
    error = None
    generated_legacy_export = False
    exported_legacy_root: pathlib.Path | None = None
    try:
        require_file(args.rust_bin, "Rust release binary")
        require_file(args.rust_hash_bench, "Rust hash benchmark helper")
        work_context = tempfile.TemporaryDirectory(prefix="gyp_d23_")
        work_root = pathlib.Path(work_context.name)
        try:
            if args.legacy_root is not None:
                legacy_root = args.legacy_root
                legacy_meta = {
                    "mode": "pre-existing --legacy-root (caller-supplied)",
                    "read_only_enforced": False,
                    "manifest_version": manifest_version(legacy_root),
                }
            else:
                legacy_root = work_root / "legacy" / args.legacy_commit
                export_legacy(args.repo, args.legacy_commit, legacy_root)
                generated_legacy_export = True
                exported_legacy_root = legacy_root
                read_only = set_tree_read_only(legacy_root)
                legacy_meta = {
                    "mode": "git archive read-only export",
                    "commit": args.legacy_commit,
                    "read_only_enforced": read_only,
                    "manifest_version": manifest_version(legacy_root),
                }
            require_file(legacy_root / "cli.py", "legacy cli.py")
            require_file(
                legacy_root / "guangyapan" / "hash_utils.py", "legacy hash_utils.py"
            )
            legacy_meta["tree"] = tree_size(legacy_root)
            results["environment"] = collect_environment(args, legacy_meta)
            results["inputs"] = {
                "hash_mib": args.hash_mib,
                "hash_repeats": args.hash_repeats,
                "hash_warmup": args.hash_warmup,
                "cold_start_repeats": args.cold_start_repeats,
                "load_repeats": args.load_repeats,
                "cli_repeats": args.cli_repeats,
                "server_timeout_seconds": args.server_timeout,
                "load_conditions": [
                    {"concurrency": c, "tasks": t} for c, t in LOAD_CONDITIONS
                ],
                "load_paths": list(LOAD_PATHS),
            }
            benchmarks = results["benchmarks"]
            benchmark_order = (
                ("cold_start_to_http_ready", lambda: benchmark_cold_start(args, legacy_root, work_root)),
                ("http_load_rss_and_throughput", lambda: benchmark_http_load(args, legacy_root, work_root)),
                ("hash_throughput", lambda: benchmark_hash(args, legacy_root, work_root)),
                ("cli_help_latency", lambda: benchmark_cli_help(args, legacy_root, work_root)),
            )
            for name, runner in benchmark_order:
                print(f"[D23] running {name} ...", flush=True)
                benchmarks[name] = runner()
            benchmarks["download_queue_loopback"] = {
                "status": "N/A",
                "reason": (
                    "Both the sealed legacy (a422a06) download queue and Rust main obtain "
                    "signed download URLs through the real Guangyapan cloud client using "
                    "server-side credentials; the production routes expose no injectable "
                    "base URL / fake-cloud hook, so a local loopback download queue cannot "
                    "be driven without touching real cloud or changing business code. "
                    "No download-queue numbers were measured or estimated."
                ),
                "measured": None,
            }
            benchmarks["footprint"] = benchmark_footprint(args, legacy_root)
        finally:
            if generated_legacy_export and exported_legacy_root is not None:
                restore_tree_permissions(exported_legacy_root)
            work_context.cleanup()
    except BaseException as exc:  # noqa: BLE001 - report and preserve partial results
        error = {
            "type": type(exc).__name__,
            "message": str(exc),
            "traceback": traceback.format_exc(),
        }
        results["error"] = error
        print(traceback.format_exc(), file=sys.stderr)
    try:
        write_outputs(results, args.output_dir)
    except Exception as write_exc:  # noqa: BLE001
        print(f"failed to write benchmark outputs: {write_exc}", file=sys.stderr)
        return 1
    print(
        f"[D23] wrote {args.output_dir / 'benchmark.json'} and "
        f"{args.output_dir / 'benchmark.md'}",
        flush=True,
    )
    return 1 if error else 0


if __name__ == "__main__":
    raise SystemExit(main())
