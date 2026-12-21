"""Isolated sandbox harness for legacy fnOS install/upgrade/uninstall script tests.

Every destructive command the legacy ``cmd/*`` scripts may invoke (pkill, fuser,
kill, systemctl, chmod, chown, useradd/groupadd, nohup, pip, ...) is replaced by
controlled shell shims injected through ``BASH_ENV`` (fast, no process spawn),
with identical executable wrappers also placed first on ``PATH`` as a fallback
for any subprocess that resets its shell environment. Mutating coreutils
(cp/mkdir/rm/mv) are guarded so they only ever touch paths inside the per-test
sandbox; any path outside the sandbox is logged as ``*_skipped`` and untouched.
"""

from __future__ import annotations

import contextlib
import json
import os
import shutil
import stat
import subprocess
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

REPO_ROOT = Path(__file__).resolve().parents[2]
CMD_DIR = REPO_ROOT / "cmd"
RUST_CMD_DIR = REPO_ROOT / "packaging" / "rust" / "cmd"

LEGACY_CMD_FILES = [
    "config_callback",
    "config_init",
    "install_callback",
    "install_init",
    "main",
    "uninstall_callback",
    "uninstall_init",
    "upgrade_callback",
    "upgrade_init",
]

STUB_TOOLS = [
    "pkill",
    "fuser",
    "systemctl",
    "groupadd",
    "useradd",
    "chmod",
    "chown",
    "sleep",
    "pgrep",
    "id",
    "kill",
    "nohup",
    "python3",
    "stat",
    "ls",
    "head",
    "seq",
    "cat",
    "cp",
    "mkdir",
    "rm",
    "mv",
]

REAL_TOOLS = {
    "ls": "/usr/bin/ls",
    "cp": "/usr/bin/cp",
    "mkdir": "/usr/bin/mkdir",
    "rm": "/usr/bin/rm",
    "mv": "/usr/bin/mv",
    "stat": "/usr/bin/stat",
}


def to_posix(path: str | Path) -> str:
    """Convert a host path to the POSIX form understood by Git Bash / MSYS."""
    text = Path(path).resolve().as_posix()
    if len(text) > 1 and text[1] == ":":
        return "/" + text[0].lower() + text[2:]
    return text


def _probe_bash(candidate: str, probe_dir: Path) -> bool:
    """A usable bash must not prepend its own dirs ahead of our stub PATH."""
    env = {
        "PATH": f"{to_posix(probe_dir)}:/usr/bin:/bin",
        "LC_ALL": "C",
    }
    try:
        result = subprocess.run(
            [candidate, "-c", "command -v ls"],
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            env=env,
            timeout=15,
        )
    except OSError:
        return False
    if result.returncode != 0:
        return False
    return result.stdout.strip() == f"{to_posix(probe_dir)}/ls"


_BASH: str | None = None


def find_bash() -> str:
    """Locate a bash whose PATH honours the stub directory first.

    On Windows, ``shutil.which("bash")`` may resolve to the WSL launcher, and
    ``Git\\bin\\bash.exe`` (the wrapper) prepends ``/mingw64/bin`` and
    ``/usr/bin`` which would shadow stubbed tools. ``Git\\usr\\bin\\bash.exe``
    preserves the supplied PATH order, so it is probed first.
    """
    global _BASH
    if _BASH is not None:
        return _BASH
    candidates: list[str] = []
    override = os.environ.get("GYP_BASH")
    if override:
        candidates.append(override)
    if os.name == "nt":
        git = shutil.which("git")
        if git:
            git_path = Path(git).resolve()
            for base in (git_path.parent.parent, git_path.parent.parent.parent):
                candidates.append(str(base / "usr" / "bin" / "bash.exe"))
                candidates.append(str(base / "bin" / "bash.exe"))
        candidates.extend(
            [
                r"C:\Program Files\Git\usr\bin\bash.exe",
                r"C:\Program Files\Git\bin\bash.exe",
            ]
        )
    candidates.extend(["/bin/bash", "/usr/bin/bash"])
    seen: set[str] = set()
    ordered: list[str] = []
    for item in candidates:
        if not item or item in seen:
            continue
        seen.add(item)
        if Path(item).is_file():
            ordered.append(item)

    with tempfile.TemporaryDirectory(prefix="gyp_bash_probe_") as probe:
        probe_dir = Path(probe)
        (probe_dir / "ls").write_text("#!/bin/bash\nexit 0\n", encoding="utf-8")
        os.chmod(probe_dir / "ls", 0o700)
        for candidate in ordered:
            if _probe_bash(candidate, probe_dir):
                _BASH = candidate
                return candidate
    raise RuntimeError(
        "No usable bash found (need one that preserves PATH order; set GYP_BASH)"
    )


def _shell_lib() -> str:
    """Return the BASH_ENV shim library shared by functions and wrappers."""
    lib = r'''
log_event() {
  local tool="$1"; shift
  { printf '%s' "$tool"; for a in "$@"; do printf '\t%s' "$a"; done; printf '\n'; } >> "$GYP_STUB_LOG"
}

all_inside() {
  local p
  for p in "$@"; do
    case "$p" in
      "$GYP_SANDBOX"|"$GYP_SANDBOX"/*) ;;
      *) return 1 ;;
    esac
  done
  return 0
}

stub_paths() {
  STUB_PATHS=()
  local skip_next=0 a
  for a in "$@"; do
    if [ "$skip_next" = 1 ]; then skip_next=0; continue; fi
    case "$a" in
      --) ;;
      -m|-t|-S|--suffix|--target-directory) skip_next=1 ;;
      -*) ;;
      *) STUB_PATHS+=("$a") ;;
    esac
  done
}

pkill() { log_event pkill "$@"; return 0; }
fuser() { log_event fuser "$@"; return 0; }
systemctl() { log_event systemctl "$@"; return 0; }
groupadd() { log_event groupadd "$@"; return 0; }
useradd() { log_event useradd "$@"; return 0; }
chmod() { log_event chmod "$@"; return 0; }
chown() { log_event chown "$@"; return 0; }
sleep() { log_event sleep "$@"; return 0; }
pgrep() { log_event pgrep "$@"; return "${GYP_PGREP_RC:-0}"; }
id() { log_event id "$@"; return "${GYP_ID_RC:-0}"; }

kill() {
  log_event kill "$@"
  local sig="$1" pid="$2" mode="${GYP_KILL_MODE:-alive}" state="${GYP_KILL_STATE:-}" deadpid=""
  if [ "$sig" = "-0" ]; then
    if [ "$mode" = "dies_on_term" ] && [ -n "$state" ] && [ -f "$state" ]; then
      IFS= read -r deadpid < "$state" || true
      if [ "$deadpid" = "$pid" ]; then return 1; fi
    fi
    return "${GYP_KILL0_RC:-0}"
  fi
  if [ "$sig" = "-TERM" ] || [ "$sig" = "-15" ]; then
    if [ "$mode" = "dies_on_term" ] && [ -n "$state" ]; then
      printf '%s' "$pid" > "$state"
    fi
  fi
  return 0
}

nohup() {
  log_event nohup "$@"
  printf 'nohup_env\tCONFIG_PATH=%s\tPORT=%s\n' "${CONFIG_PATH:-<unset>}" "${PORT:-<unset>}" >> "$GYP_STUB_LOG"
  return 0
}

python3() {
  log_event python3 "$@"
  local code="" prev="" a
  for a in "$@"; do
    if [ "$prev" = "-c" ]; then code="$a"; fi
    prev="$a"
  done
  case "$code" in
    *"import oss2"*)
      printf 'python3_event\tOSS2_CHECK\n' >> "$GYP_STUB_LOG"
      return "${GYP_OSS2_RC:-0}"
      ;;
    *socket*)
      local port="" re="127\\.0\\.0\\.1'?, *([0-9]+)"
      if [[ "$code" =~ $re ]]; then port="${BASH_REMATCH[1]}"; fi
      printf 'python3_event\tPORT_PROBE\t%s\n' "$port" >> "$GYP_STUB_LOG"
      local mode="${GYP_PORT_MODE:-closed}"
      case "$mode" in
        open) return 0 ;;
        closed) return 1 ;;
        open-after:*)
          local n="${mode#open-after:}" counter="$GYP_PORT_COUNTER" c=0
          if [ -f "$counter" ]; then IFS= read -r c < "$counter" || true; fi
          c=$((c + 1))
          printf '%s' "$c" > "$counter"
          if [ "$c" -gt "$n" ]; then return 0; else return 1; fi
          ;;
        *) return 1 ;;
      esac
      ;;
    *)
      printf 'python3_event\tUNKNOWN\n' >> "$GYP_STUB_LOG"
      return 1
      ;;
  esac
}

stat() {
  log_event stat "$@"
  if [ -n "${GYP_STAT_SIZE:-}" ]; then printf '%s\n' "$GYP_STAT_SIZE"; return 0; fi
  @@STAT@@ "$@"
}

ls() {
  log_event ls "$@"
  local status=0 a mapped found m
  for a in "$@"; do
    case "$a" in -*) continue ;; esac
    case "$a" in
      /usr/local/apps*) mapped="$GYP_FAKE_ROOT/usr_local_apps${a#/usr/local/apps}" ;;
      /vol*) mapped="$GYP_FAKE_ROOT$a" ;;
      *) mapped="$a" ;;
    esac
    if [[ "$mapped" == *'*'* || "$mapped" == *'?'* || "$mapped" == *'['* ]]; then
      found=0
      while IFS= read -r m; do
        [ -n "$m" ] || continue
        printf '%s\n' "$m"
        found=1
      done < <(compgen -G "$mapped")
      if [ "$found" -eq 0 ]; then
        printf "ls: cannot access '%s': No such file or directory\n" "$mapped" >&2
        status=2
      fi
    else
      if [ -e "$mapped" ]; then
        printf '%s\n' "$mapped"
      else
        printf "ls: cannot access '%s': No such file or directory\n" "$mapped" >&2
        status=2
      fi
    fi
  done
  return "$status"
}

head() {
  local n=10
  if [ "$1" = "-n" ]; then n="$2"; shift 2; fi
  local line i=0
  while IFS= read -r line; do
    printf '%s\n' "$line"
    i=$((i + 1))
    if [ "$i" -ge "$n" ]; then break; fi
  done
  return 0
}

seq() {
  local first=1 last="$1" i
  if [ "$#" -ge 2 ]; then first="$1"; last="$2"; fi
  for ((i = first; i <= last; i++)); do printf '%s\n' "$i"; done
  return 0
}

cat() {
  local f line
  for f in "$@"; do
    if [ -r "$f" ]; then
      while IFS= read -r line || [ -n "$line" ]; do printf '%s\n' "$line"; done < "$f"
    else
      return 1
    fi
  done
  return 0
}

cp() {
  log_event cp "$@"
  stub_paths "$@"
  if [ "${#STUB_PATHS[@]}" -gt 0 ] && all_inside "${STUB_PATHS[@]}"; then
    @@CP@@ "$@"
    return $?
  fi
  printf 'cp_skipped\t%s\n' "$*" >> "$GYP_STUB_LOG"
  return 0
}

mkdir() {
  log_event mkdir "$@"
  stub_paths "$@"
  if [ "${#STUB_PATHS[@]}" -gt 0 ] && all_inside "${STUB_PATHS[@]}"; then
    @@MKDIR@@ "$@"
    return $?
  fi
  printf 'mkdir_skipped\t%s\n' "$*" >> "$GYP_STUB_LOG"
  return 0
}

rm() {
  log_event rm "$@"
  stub_paths "$@"
  if [ "${#STUB_PATHS[@]}" -gt 0 ] && all_inside "${STUB_PATHS[@]}"; then
    @@RM@@ "$@"
    return $?
  fi
  printf 'rm_skipped\t%s\n' "$*" >> "$GYP_STUB_LOG"
  return 0
}

mv() {
  log_event mv "$@"
  stub_paths "$@"
  if [ "${#STUB_PATHS[@]}" -gt 0 ] && all_inside "${STUB_PATHS[@]}"; then
    @@MV@@ "$@"
    return $?
  fi
  printf 'mv_skipped\t%s\n' "$*" >> "$GYP_STUB_LOG"
  return 0
}

trap 'wait 2>/dev/null || true' EXIT
'''
    for key, value in REAL_TOOLS.items():
        lib = lib.replace(f"@@{key.upper()}@@", value)
    return lib


_WRAPPER = '''#!/bin/bash
. "$GYP_STUB_ENV"
tool="${0##*/}"
if [ "$(type -t "$tool")" = "function" ]; then
  "$tool" "$@"
else
  echo "stub library missing function: $tool" >&2
  exit 127
fi
'''


def install_stubs(bin_dir: Path, env_file: Path) -> None:
    """Create PATH wrapper executables plus the BASH_ENV shim library."""
    bin_dir.mkdir(parents=True, exist_ok=True)
    env_file.write_text(_shell_lib(), encoding="utf-8", newline="\n")
    with contextlib.suppress(OSError):
        env_file.chmod(0o700)
    for tool in STUB_TOOLS:
        path = bin_dir / tool
        path.write_text(_WRAPPER, encoding="utf-8", newline="\n")
        with contextlib.suppress(OSError):
            path.chmod(0o700)


@dataclass
class Event:
    tool: str
    args: tuple[str, ...]

    def as_tuple(self) -> tuple[str, ...]:
        return (self.tool,) + self.args


@dataclass
class RunResult:
    returncode: int
    stdout: str
    stderr: str
    events: list[Event] = field(default_factory=list)

    def calls(self, *tools: str) -> list[Event]:
        if not tools:
            return list(self.events)
        wanted = set(tools)
        return [e for e in self.events if e.tool in wanted]

    def call_args(self, tool: str) -> list[tuple[str, ...]]:
        return [e.args for e in self.events if e.tool == tool]

    def probes(self) -> list[str]:
        return [
            e.args[1]
            for e in self.events
            if e.tool == "python3_event"
            and len(e.args) >= 2
            and e.args[0] == "PORT_PROBE"
        ]

    def nohup_env(self) -> dict[str, str]:
        for event in self.events:
            if event.tool == "nohup_env":
                mapping: dict[str, str] = {}
                for item in event.args:
                    if "=" in item:
                        key, value = item.split("=", 1)
                        mapping[key] = value
                return mapping
        return {}

    def tool_sequence(self, tools: tuple[str, ...] | None = None) -> list[tuple[str, ...]]:
        out: list[tuple[str, ...]] = []
        for event in self.events:
            if tools is not None and event.tool not in tools:
                continue
            out.append(event.as_tuple())
        return out


def parse_log(log_path: str | Path) -> list[Event]:
    events: list[Event] = []
    path = Path(log_path)
    if not path.exists():
        return events
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line:
            continue
        parts = line.split("\t")
        events.append(Event(parts[0], tuple(parts[1:])))
    return events


class Sandbox:
    """Per-test isolated fake fnOS layout plus stub PATH / BASH_ENV."""

    def __init__(self, root: str | Path, stub_bin: Path, stub_env: Path):
        self.root = Path(root)
        self.root.mkdir(parents=True, exist_ok=True)
        self.posix = to_posix(self.root)
        self.stub_bin = stub_bin
        self.stub_bin_posix = to_posix(stub_bin)
        self.stub_env = stub_env
        self.stub_env_posix = to_posix(stub_env)
        self.fake_root = self.root / "roots"
        self.appdest = self.root / "appdest"
        self.appvar = self.root / "appvar"
        self.data_dir = self.appvar
        self.target_dir = self.appdest
        self.stub_log = self.root / "stub.log"
        self.counters = self.root / "counters"
        self.port_counter = self.counters / "port_probe"
        self.kill_state = self.counters / "kill_state"
        for directory in (
            self.fake_root,
            self.appdest,
            self.appvar,
            self.counters,
            self.fake_root / "vol1" / "@appcenter" / "guangyapan",
            self.fake_root / "vol1" / "@appdata" / "guangyapan",
        ):
            directory.mkdir(parents=True, exist_ok=True)
        self._bash = find_bash()

    # -- filesystem helpers -------------------------------------------------
    def data(self, *parts: str) -> Path:
        return self.data_path.joinpath(*parts)

    @property
    def data_path(self) -> Path:
        return self.data_dir

    def target(self, *parts: str) -> Path:
        return self.target_path.joinpath(*parts)

    @property
    def target_path(self) -> Path:
        return self.target_dir

    def write(self, path: Path, content: str | bytes = "") -> Path:
        path.parent.mkdir(parents=True, exist_ok=True)
        if isinstance(content, bytes):
            path.write_bytes(content)
        else:
            path.write_text(content, encoding="utf-8", newline="\n")
        return path

    def fake_config(self, *, app: str, marker: str) -> Path:
        """Place a valid user config under the sandbox fake /vol layout."""
        assert app in ("appcenter", "appdata")
        path = self.fake_root / "vol1" / f"@{app}" / "guangyapan" / "config.json"
        self.write(path, user_config(marker))
        return path

    # -- execution ----------------------------------------------------------
    def run(
        self,
        script: str | Path,
        *args: str,
        use_trim: bool = True,
        env_overrides: dict[str, str] | None = None,
        script_override: str | Path | None = None,
    ) -> RunResult:
        if script_override is not None:
            script_path = Path(script_override)
        elif isinstance(script, Path):
            script_path = script
        else:
            script_path = CMD_DIR / script
        env = dict(os.environ)
        for key in list(env):
            if key.startswith("GYP_") or key in ("TRIM_APPDEST", "TRIM_PKGVAR", "BASH_ENV"):
                del env[key]
        env["PATH"] = f"{self.stub_bin_posix}:/usr/bin:/bin"
        env["LC_ALL"] = "C"
        env["HOME"] = self.posix
        env["BASH_ENV"] = self.stub_env_posix
        env["GYP_STUB_ENV"] = self.stub_env_posix
        env["GYP_STUB_LOG"] = to_posix(self.stub_log)
        env["GYP_SANDBOX"] = self.posix
        env["GYP_FAKE_ROOT"] = to_posix(self.fake_root)
        env["GYP_PORT_MODE"] = "closed"
        env["GYP_PORT_COUNTER"] = to_posix(self.port_counter)
        env["GYP_KILL_STATE"] = to_posix(self.kill_state)
        env["GYP_OSS2_RC"] = "0"
        env["GYP_PGREP_RC"] = "0"
        env["GYP_ID_RC"] = "0"
        env["GYP_KILL_MODE"] = "alive"
        env["GYP_KILL0_RC"] = "0"
        if use_trim:
            env["TRIM_APPDEST"] = to_posix(self.target_path)
            env["TRIM_PKGVAR"] = to_posix(self.data_path)
        if env_overrides:
            env.update(env_overrides)

        for path in (self.stub_log, self.port_counter, self.kill_state):
            if path.exists():
                path.unlink()
        self.stub_log.write_text("", encoding="utf-8")

        result = subprocess.run(
            [self._bash, to_posix(script_path), *args],
            capture_output=True,
            encoding="utf-8",
            errors="replace",
            env=env,
            cwd=str(self.root),
            timeout=60,
        )
        return RunResult(
            returncode=result.returncode,
            stdout=result.stdout,
            stderr=result.stderr,
            events=parse_log(self.stub_log),
        )


def user_config(marker: str) -> str:
    """Synthetic valid legacy user config (no real credentials)."""
    return json.dumps(
        {
            "access_token": f"synthetic-{marker}",
            "download_dir": f"/vol1/1000/{marker}",
            "strm_config": {"enable": True, "marker": marker},
        },
        ensure_ascii=False,
        indent=2,
    ) + "\n"


def json_text(obj: Any) -> str:
    return json.dumps(obj, ensure_ascii=False, indent=2) + "\n"


def read_bytes(path: str | Path) -> bytes:
    return Path(path).read_bytes()


def copy_script(
    name: str,
    dest: str | Path,
    *,
    replace: tuple[str, str] | None = None,
) -> tuple[Path, bytes]:
    """Copy a legacy cmd script into the sandbox, optionally injecting a fault.

    Returns the written path and the original bytes (for explicit restore).
    """
    source = CMD_DIR / name
    original = source.read_bytes()
    if replace is not None:
        old, new = replace
        text = original.decode("utf-8").replace("\r\n", "\n")
        count = text.count(old)
        if count != 1:
            raise AssertionError(
                f"fault injection target must occur exactly once in {name}, got {count}: {old!r}"
            )
        mutated = text.replace(old, new).encode("utf-8")
        if mutated == original:
            raise AssertionError("fault injection produced identical bytes")
    else:
        mutated = original
    target = Path(dest)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_bytes(mutated)
    with contextlib.suppress(OSError):
        target.chmod(0o700)
    return target, original


def restore_script(path: str | Path, original: bytes) -> None:
    target = Path(path)
    target.write_bytes(original)
    with contextlib.suppress(OSError):
        target.chmod(0o700)


class StubBin:
    """Process-wide shared stub directory and shim library (env-driven)."""

    def __init__(self) -> None:
        self.temp = tempfile.TemporaryDirectory(prefix="gyp_upgrade_stubs_")
        self.path = Path(self.temp.name) / "bin"
        self.env_file = Path(self.temp.name) / "stub_env.sh"
        install_stubs(self.path, self.env_file)

    def close(self) -> None:
        self.temp.cleanup()


def executable_mode(path: str | Path) -> bool:
    return bool(os.stat(path).st_mode & stat.S_IXUSR)
