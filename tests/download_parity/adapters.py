"""Adapters that expose the legacy download execution chain to the tests.

Two isolated legacy entries are wrapped with one small, normalized surface so
the same assertions can later drive a Rust target:

``LegacyFileDownloaderTarget``
    the native download module ``guangyapan.downloader.FileDownloader``
    (``download(url, output_path, progress_callback, task_id)``).

``LegacyQueueTarget``
    the transfer queue in ``guangyapan.web_server.GuangyapanApp`` with a fake
    cloud client whose ``get_download_url`` points at the loopback mock file
    source (``start_download_task`` / retry / cancel / conflict / delete).

``LegacyFileDownloaderTarget.download`` never swallows errors: an exception
raised by the legacy implementation is captured in ``Outcome.raised`` so a
test can distinguish "returned False" from "raised", which is part of the
observed legacy contract.
"""

# ruff: noqa: UP031, UP035, UP006, UP007, UP045, UP009

from __future__ import annotations

import json
import os
import shlex
import subprocess
import threading
from dataclasses import dataclass, field
from typing import Any

from harness import load_legacy


@dataclass
class Outcome:
    ok: bool = False
    raised: BaseException | None = None
    events: list[dict[str, Any]] = field(default_factory=list)
    return_value: Any = None

    def described(self) -> str:
        return f"ok={self.ok!r} raised={self.raised!r} events={len(self.events)}"


def _legacy_file_downloader(use_aria2: bool, rate_bps: int = 0):
    downloader_mod, ratelimit_mod, _ = load_legacy()
    limiter = ratelimit_mod.TokenBucket(rate_bps) if rate_bps else None
    return downloader_mod.FileDownloader(use_aria2=use_aria2, rate_limiter=limiter)


class LegacyFileDownloaderTarget:
    """One ``FileDownloader`` instance with a normalized ``download`` call."""

    def __init__(self, use_aria2: bool = False, rate_bps: int = 0):
        self.downloader = _legacy_file_downloader(use_aria2=use_aria2, rate_bps=rate_bps)
        self.kind = "legacy-file-downloader"
        self.events: list[dict[str, Any]] = []
        self._events_lock = threading.Lock()

    @property
    def uses_aria2(self) -> bool:
        return bool(self.downloader.use_aria2)

    def _on_progress(self, update):
        with self._events_lock:
            self.events.append(dict(update))

    def download(self, url: str, output_path: str, task_id: str = "") -> Outcome:
        outcome = Outcome()
        try:
            outcome.return_value = self.downloader.download(
                url, output_path, self._on_progress, task_id=task_id
            )
            outcome.ok = bool(outcome.return_value)
        except BaseException as exc:  # noqa: BLE001 - contract records the raise
            outcome.raised = exc
            outcome.ok = False
        outcome.events = list(self.events)
        return outcome

    def cancel(self, task_id: str):
        self.downloader.cancel_task(task_id)

    def mark_cancelled(self, task_id: str):
        """Add task_id to the cancelled set without an active process."""
        with self.downloader.lock:
            self.downloader.cancelled_tasks.add(task_id)

    def is_cancelled(self, task_id: str) -> bool:
        return self.downloader.is_cancelled(task_id)


class _NullLogger:
    """Collects app logs without touching stdout (Windows console is GBK)."""

    def __init__(self):
        self.records: list[dict] = []

    def log(self, level, category, message, details=None):
        self.records.append({
            "level": level, "category": category,
            "message": message, "details": details,
        })


def engine_command():
    """Embedded-engine adapter command from ``DOWNLOAD_PARITY_ENGINE_CMD``."""
    raw = os.environ.get("DOWNLOAD_PARITY_ENGINE_CMD", "").strip()
    return shlex.split(raw) if raw else None


class EngineCommandTarget:
    """Library-agnostic process adapter for the embedded download engine.

    Protocol (JSON lines, one request on stdin)::

        {"op": "download", "url": ..., "output_path": ..., "task_id": ...,
         "resume": true, "rate_limit_bps": 0}

    stdout may carry progress objects; the final object must be::

        {"event": "result", "ok": true|false, "error": null|"..."}

    Nothing here depends on argv, temporary file names or engine internals.
    """

    def __init__(self, cmd=None, rate_bps: int = 0, timeout: float = 60.0):
        self.cmd = list(cmd) if cmd else engine_command()
        self.rate_bps = int(rate_bps or 0)
        self.timeout = timeout
        self.kind = "engine-command"
        self.events: list[dict[str, Any]] = []

    def download(self, url: str, output_path: str, task_id: str = "", resume: bool = True) -> Outcome:
        if not self.cmd:
            raise RuntimeError("DOWNLOAD_PARITY_ENGINE_CMD is not configured")
        request = {
            "op": "download",
            "url": url,
            "output_path": output_path,
            "task_id": task_id,
            "resume": bool(resume),
            "rate_limit_bps": self.rate_bps,
        }
        outcome = Outcome()
        try:
            proc = subprocess.run(
                self.cmd,
                input=json.dumps(request).encode("utf-8"),
                capture_output=True,
                timeout=self.timeout,
                cwd=os.path.dirname(os.path.abspath(output_path)) or None,
            )
            text = (proc.stdout or b"").decode("utf-8", "replace")
            result = None
            for line in text.splitlines():
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                except ValueError:
                    continue
                if obj.get("event") == "result":
                    result = obj
                else:
                    self.events.append(obj)
            outcome.events = list(self.events)
            if result is None:
                outcome.ok = False
                outcome.raised = RuntimeError(
                    "engine adapter produced no result object (rc=%s, stderr=%r)"
                    % (proc.returncode, (proc.stderr or b"").decode("utf-8", "replace")[-400:]))
            else:
                outcome.ok = bool(result.get("ok"))
                err = result.get("error")
                outcome.raised = None if outcome.ok or not err else RuntimeError(str(err))
        except BaseException as exc:  # noqa: BLE001 - contract records the raise
            outcome.raised = exc
            outcome.ok = False
        return outcome

    def cancel(self, task_id: str):
        raise NotImplementedError("engine command adapter has no cancel operation")


class FakeCloudClient:
    """Loopback-only cloud client double: only the download URL lookup."""

    def __init__(self, urls: dict[str, Any]):
        self.urls = dict(urls)
        self.calls: list[str] = []
        self.children: dict[str, list[dict]] = {}
        self.config: dict[str, Any] = {}
        self.lock = threading.Lock()

    def get_download_url(self, file_id: str):
        with self.lock:
            self.calls.append(file_id)
        value = self.urls.get(file_id)
        if value is None:
            raise RuntimeError("未能获取到下载直链 (请检查网盘账号或文件是否存在)")
        if isinstance(value, BaseException):
            raise value
        return {"signedURL": value}

    def list_all_files(self, parent_id: str = ""):
        return list(self.children.get(parent_id, []))

    def update_config(self, patch: dict):
        self.config.update(patch or {})
        return self.config


def make_legacy_app(tmpdir: str, urls: dict[str, Any], *, max_concurrent: int = 2,
                    rate_bps: int = 0, use_aria2: bool = False):
    """Build an isolated ``GuangyapanApp`` queue without cloud/strm side effects.

    Uses ``__new__`` so no config file, logger thread, STRM scheduler or
    integration manager is started; only the download queue surface exists.
    Returns ``(app, cloud_client)``.
    """
    _, _, web_server = load_legacy()
    app = web_server.GuangyapanApp.__new__(web_server.GuangyapanApp)
    cloud = FakeCloudClient(urls)
    app.config_path = os.path.join(tmpdir, "config.json")
    app.client = cloud
    app.downloads = {}
    app.upload_tasks = {}
    app.folder_upload_tasks = {}
    app.download_queue_lock = threading.Lock()
    app.upload_lock = threading.Lock()
    app.folder_upload_lock = threading.Lock()
    app._task_seq = 0
    app.max_concurrent_downloads = max_concurrent
    app.max_concurrent_uploads = 2
    app.logger = _NullLogger()
    app.download_dir = os.path.join(tmpdir, "downloads")
    os.makedirs(app.download_dir, exist_ok=True)
    downloader_mod, ratelimit_mod, _ = load_legacy()
    app.download_limiter = ratelimit_mod.TokenBucket(rate_bps)
    app.downloader = downloader_mod.FileDownloader(
        use_aria2=use_aria2, rate_limiter=app.download_limiter
    )
    return app, cloud
