"""Isolated harness for the hash-kernel parity judge (tests/hash_parity/ only).

* deterministic test-file builders (patterned bytes or zero-filled sparse files)
  under per-test temporary directories;
* target adapters: the legacy ``guangyapan.hash_utils`` module (optionally from
  a disposable copy via ``HASH_PARITY_MODULE_ROOT``) and an engine-agnostic
  JSON-lines command adapter for the Rust kernel
  (``HASH_PARITY_TARGET_CMD``);
* no network is used at all; nothing is written outside the temp directory.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, S324, UP031

import hashlib
import json
import os
import shlex
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
PATTERN_CHUNK = 65536
_LEGACY_CACHE = {}


# --------------------------------------------------------------------------- #
# module loading (supports a mutated disposable copy)
# --------------------------------------------------------------------------- #
def module_root() -> Path:
    return Path(os.environ.get("HASH_PARITY_MODULE_ROOT") or REPO_ROOT)


def load_legacy():
    root = str(module_root())
    if root in _LEGACY_CACHE:
        return _LEGACY_CACHE[root]
    for name in list(sys.modules):
        if name == "guangyapan" or name.startswith("guangyapan."):
            del sys.modules[name]
    sys.path.insert(0, root)
    try:
        import guangyapan.hash_utils as hash_utils
    finally:
        try:
            sys.path.remove(root)
        except ValueError:
            pass
    _LEGACY_CACHE[root] = hash_utils
    return hash_utils


# --------------------------------------------------------------------------- #
# deterministic files
# --------------------------------------------------------------------------- #
def pattern_chunk(seed: str, index: int, length: int = PATTERN_CHUNK) -> bytes:
    """Deterministic pseudo-random bytes for (seed, chunk index)."""
    return hashlib.shake_256(("%s:%d" % (seed, index)).encode("utf-8")).digest(length)


def iter_pattern(size: int, seed: str):
    produced = 0
    index = 0
    while produced < size:
        length = min(PATTERN_CHUNK, size - produced)
        yield pattern_chunk(seed, index, length)
        produced += length
        index += 1


def build_file(path: str, size: int, kind: str = "pattern", seed: str = "hp") -> str:
    """Create a test file. ``zeros`` uses truncate() (sparse/zero-filled) for huge sizes."""
    directory = os.path.dirname(path)
    if directory:
        os.makedirs(directory, exist_ok=True)
    if kind == "zeros":
        with open(path, "wb") as f:
            f.truncate(size)
    else:
        with open(path, "wb") as f:
            for chunk in iter_pattern(size, seed):
                f.write(chunk)
    return path


def temp_dir(prefix: str = "hp_") -> str:
    return tempfile.mkdtemp(prefix=prefix)


def cleanup_dir(path: str):
    shutil.rmtree(path, ignore_errors=True)


# --------------------------------------------------------------------------- #
# targets
# --------------------------------------------------------------------------- #
@dataclass
class HashOutcome:
    ok: bool = False
    result: Any = None
    raised: BaseException | None = None
    progress: list = field(default_factory=list)
    raw_output: str = ""

    def described(self) -> str:
        return "ok=%r result=%r raised=%r progress=%d" % (
            self.ok, self.result, self.raised, len(self.progress))


class CancelFlag:
    """Mimics the legacy cancel_event interface (``is_set()``)."""

    def __init__(self, when: str = "never"):
        self.when = when
        self.set_flag = False

    def is_set(self) -> bool:
        return self.set_flag

    def set(self):
        self.set_flag = True


class LegacyHashTarget:
    kind = "legacy"

    def __init__(self):
        self.mod = load_legacy()

    def all(self, path: str, cancel_when: str = "never", record_progress: bool = False) -> HashOutcome:
        outcome = HashOutcome()
        flag = CancelFlag() if cancel_when != "never" else None
        if cancel_when == "before" and flag is not None:
            flag.set()

        def on_progress(offset, total):
            outcome.progress.append((offset, total))
            first = cancel_when == "first_progress" and len(outcome.progress) == 1
            final = cancel_when == "final_progress" and offset == total
            if flag is not None and (first or final):
                flag.set()

        try:
            if record_progress or cancel_when != "never":
                outcome.result = self.mod.calculate_all_hashes(
                    path, cancel_event=flag, progress_callback=on_progress)
            else:
                outcome.result = self.mod.calculate_all_hashes(path)
            outcome.ok = True
        except BaseException as exc:  # noqa: BLE001 - contract records the raise
            outcome.raised = exc
            outcome.ok = False
        return outcome

    def gcid_cid(self, path: str) -> HashOutcome:
        outcome = HashOutcome()
        try:
            outcome.result = self.mod.calculate_gcid_cid(path)
            outcome.ok = True
        except BaseException as exc:  # noqa: BLE001
            outcome.raised = exc
            outcome.ok = False
        return outcome

    def md5(self, path: str) -> HashOutcome:
        outcome = HashOutcome()
        try:
            outcome.result = self.mod.calculate_file_md5(path)
            outcome.ok = True
        except BaseException as exc:  # noqa: BLE001
            outcome.raised = exc
            outcome.ok = False
        return outcome


def target_command():
    raw = os.environ.get("HASH_PARITY_TARGET_CMD", "").strip()
    return shlex.split(raw) if raw else None


def target_caps():
    """Declared optional capabilities of the configured target (comma separated).

    Recognized: ``progress`` (legacy 16 MiB/EOF cadence), ``cancel`` (pre-cancel
    and its error message), ``timing`` (cancel at first/final progress),
    ``reader`` (stream-level short-read/shrink/grow ops).
    """
    raw = os.environ.get("HASH_PARITY_TARGET_CAPS", "")
    return {part.strip().lower() for part in raw.split(",") if part.strip()}


class CommandHashTarget:
    """Library-agnostic process adapter for the Rust hash kernel.

    Two invocation styles are accepted via ``HASH_PARITY_TARGET_CMD``:

    **A. JSON-lines stdin protocol** (no placeholders in the command).  stdin is
    one JSON object::

        {"op": "all" | "gcid_cid" | "md5", "path": "<abs path>",
         "cancel_when": "never" | "before",
         "progress": true|false}

    stdout: optional progress lines ``{"event":"progress","offset":N,"total":M}``
    and a final ``{"event":"result","ok":true,"md5":...,"gcid":...,"cid":...,
    "fileSize":N}`` or ``{"event":"result","ok":false,"error":"..."}``.

    **B. argv template mode** (command contains ``{op}`` or ``{path}``).  Extra
    placeholders are substituted when present:
    ``{cancel_when}`` (``never|before|first_progress|final_progress``),
    ``{progress}`` (``1|0``), ``{declared_size}``, ``{available_bytes}``,
    ``{short_read}``.  stdout may carry ``PROGRESS <offset> <total>`` lines and
    must end with one JSON object holding the hashes (``md5``/``gcid``/``cid``/
    ``fileSize`` as applicable; ``fileSize`` is required for reader ops).  A
    non-zero exit means failure; the error text is taken from stderr.
    """

    kind = "command"

    def __init__(self, cmd=None, timeout: float = 300.0):
        self.cmd = list(cmd) if cmd else target_command()
        self.timeout = timeout
        self.argv_mode = any(
            any(ph in arg for ph in ("{op}", "{path}", "{cancel_when}", "{progress}",
                                     "{declared_size}", "{available_bytes}", "{short_read}"))
            for arg in (self.cmd or [])
        )

    def _run(self, argv, stdin_bytes, op, cwd):
        outcome = HashOutcome()
        try:
            proc = subprocess.run(
                argv,
                input=stdin_bytes if stdin_bytes is not None else b"",
                capture_output=True,
                timeout=self.timeout,
                cwd=cwd or None,
            )
            text = (proc.stdout or b"").decode("utf-8", "replace")
            err_text = (proc.stderr or b"").decode("utf-8", "replace")
            outcome.raw_output = text
            if self.argv_mode:
                result = None
                for line in text.splitlines():
                    line = line.strip()
                    if not line:
                        continue
                    if line.startswith("PROGRESS "):
                        parts = line.split()
                        if len(parts) >= 3:
                            try:
                                outcome.progress.append((int(parts[1]), int(parts[2])))
                            except ValueError:
                                pass
                        continue
                    try:
                        obj = json.loads(line)
                    except ValueError:
                        continue
                    if isinstance(obj, dict):
                        result = dict(obj)
                        result.setdefault("ok", True)
                if proc.returncode != 0:
                    outcome.ok = False
                    outcome.raised = RuntimeError(
                        "target exited rc=%s stderr=%r" % (proc.returncode, err_text.strip()[-400:] or text[-300:]))
                    return outcome
                if result is None:
                    outcome.raised = RuntimeError(
                        "target printed no JSON object (rc=%s stderr=%r)" % (proc.returncode, err_text[-300:]))
                    outcome.ok = False
                    return outcome
            else:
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
                    elif obj.get("event") == "progress":
                        outcome.progress.append((obj.get("offset"), obj.get("total")))
                if result is None:
                    outcome.raised = RuntimeError(
                        "target produced no result object (rc=%s, stderr=%r)"
                        % (proc.returncode, err_text[-300:]))
                    outcome.ok = False
                    return outcome
            if not result.get("ok"):
                outcome.ok = False
                outcome.raised = RuntimeError(str(result.get("error") or "target reported failure"))
                return outcome
            payload = {k: v for k, v in result.items() if k not in ("event", "ok")}
            if op == "md5":
                outcome.result = payload.get("md5")
            elif op == "gcid_cid":
                outcome.result = {k: payload.get(k) for k in ("gcid", "cid", "fileSize")}
            else:
                outcome.result = {k: payload.get(k) for k in ("md5", "gcid", "cid", "fileSize")}
            outcome.ok = True
        except BaseException as exc:  # noqa: BLE001
            outcome.raised = exc
            outcome.ok = False
        return outcome

    @staticmethod
    def _norm_cancel(cancel_when: str, cancel_before: bool) -> str:
        if cancel_when == "never" and cancel_before:
            return "before"
        return cancel_when or "never"

    def _call(self, op: str, path: str, cancel_before: bool = False,
              cancel_when: str = "never", record_progress: bool = False) -> HashOutcome:
        if not self.cmd:
            raise RuntimeError("HASH_PARITY_TARGET_CMD is not configured")
        abs_path = os.path.abspath(path)
        mode = self._norm_cancel(cancel_when, cancel_before)
        if self.argv_mode:
            replacements = {
                "{op}": op,
                "{path}": abs_path,
                "{cancel_when}": mode,
                "{progress}": "1" if record_progress else "0",
            }
            argv = []
            for arg in self.cmd:
                for key, value in replacements.items():
                    arg = arg.replace(key, value)
                argv.append(arg)
            return self._run(argv, None, op, os.path.dirname(abs_path))
        request = {
            "op": op,
            "path": abs_path,
            "cancel_when": mode,
            "cancel_before": bool(cancel_before),
            "progress": bool(record_progress),
        }
        return self._run(list(self.cmd), json.dumps(request).encode("utf-8"), op, os.path.dirname(abs_path))

    def all(self, path: str, cancel_when: str = "never", record_progress: bool = False) -> HashOutcome:
        return self._call("all", path, cancel_when=cancel_when, record_progress=record_progress)

    def gcid_cid(self, path: str) -> HashOutcome:
        return self._call("gcid_cid", path)

    def md5(self, path: str) -> HashOutcome:
        return self._call("md5", path)

    def reader(self, op: str, path: str, declared_size: int, available_bytes: int,
               short_read: int = 0, cancel_when: str = "never",
               record_progress: bool = False) -> HashOutcome:
        """Stream-level op (``reader-short`` / ``reader-shrink`` / ``reader-grow``)."""
        if not self.cmd:
            raise RuntimeError("HASH_PARITY_TARGET_CMD is not configured")
        abs_path = os.path.abspath(path)
        if not self.argv_mode:
            # JSON-lines targets receive the same structured fields.
            request = {
                "op": op, "path": abs_path, "declared_size": declared_size,
                "available_bytes": available_bytes, "short_read": short_read,
                "cancel_when": cancel_when, "progress": bool(record_progress),
            }
            return self._run(list(self.cmd), json.dumps(request).encode("utf-8"), "all", os.path.dirname(abs_path))
        replacements = {
            "{op}": op,
            "{path}": abs_path,
            "{cancel_when}": cancel_when,
            "{progress}": "1" if record_progress else "0",
            "{declared_size}": str(declared_size),
            "{available_bytes}": str(available_bytes),
            "{short_read}": str(short_read),
        }
        argv = []
        for arg in self.cmd:
            for key, value in replacements.items():
                arg = arg.replace(key, value)
            argv.append(arg)
        res = self._run(argv, None, "all", os.path.dirname(abs_path))
        if res.ok and isinstance(res.result, dict):
            res.result = {k: res.result.get(k) for k in ("md5", "gcid", "cid", "fileSize")}
        return res


def all_targets(include_command: bool = False):
    """Return available targets as (label, target)."""
    targets: list[tuple[str, Any]] = [("legacy", LegacyHashTarget())]
    if include_command and target_command():
        targets.append(("command", CommandHashTarget()))
    return targets
