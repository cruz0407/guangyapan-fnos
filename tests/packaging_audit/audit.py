"""Isolated B12 packaging audit runner.

Materialises the sealed legacy source (``a422a06``) with ``git archive``, builds
the old Python FPK and the new Rust packager FPK in a temporary directory, then
compares them member-by-member with the independent raw-tar reader and runs
fault-injection controls. Nothing is written outside the temporary directory.
"""

from __future__ import annotations

import dataclasses
import io
import os
import platform
import secrets
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path
from typing import Any

from . import controls, rawtar, verify

REPO_ROOT = Path(__file__).resolve().parents[2]
SEALED_OLD_REF = "a422a06"
EXPECTED_MAIN_REF = "d031a8f"
PACKAGER_CRATE_REL = Path("packaging") / "fpk-packager"
LEGACY_BUILD_SCRIPT = Path("packaging") / "build_fpk.sh"
RUST_SCRIPTS_REL = Path("packaging") / "rust" / "cmd"


def _run(
    cmd: list[str],
    *,
    cwd: Path | None = None,
    env: dict[str, str] | None = None,
    timeout: int = 300,
) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
    )


def _git(args: list[str]) -> str:
    proc = subprocess.run(
        ["git", *args],
        cwd=str(REPO_ROOT),
        capture_output=True,
        timeout=120,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"git {' '.join(args)} failed: {proc.stderr.decode('utf-8', 'replace')}"
        )
    return proc.stdout.decode("utf-8", "replace").strip()


def materialize_ref(ref: str, dest: Path) -> Path:
    proc = subprocess.run(
        ["git", "archive", ref],
        cwd=str(REPO_ROOT),
        capture_output=True,
        timeout=120,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"git archive {ref} failed: {proc.stderr.decode('utf-8', 'replace')}"
        )
    dest.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(proc.stdout)) as archive:
        archive.extractall(dest, filter="data")
    return dest


def build_packager(temp_root: Path) -> Path:
    if shutil.which("cargo") is None:
        raise RuntimeError("cargo not found; cannot build packaging/fpk-packager")
    target_dir = temp_root / "cargo_target"
    proc = _run(
        [
            "cargo",
            "build",
            "--release",
            "--offline",
            "--manifest-path",
            str(REPO_ROOT / PACKAGER_CRATE_REL / "Cargo.toml"),
            "--target-dir",
            str(target_dir),
        ],
        timeout=600,
    )
    if proc.returncode != 0:
        raise RuntimeError(f"cargo build failed:\n{proc.stdout}\n{proc.stderr}")
    name = "fpk-packager.exe" if os.name == "nt" else "fpk-packager"
    binary = target_dir / "release" / name
    if not binary.is_file():
        raise RuntimeError(f"packager binary missing after build: {binary}")
    return binary


def run_old_build(
    repo: Path, arch: str = "all", env: dict[str, str] | None = None
) -> dict[str, Any]:
    proc = _run(
        [sys.executable, "build_fpk.py", "--arch", arch],
        cwd=repo,
        env=env,
        timeout=300,
    )
    fpks = sorted(repo.glob("guangyapan-*.fpk"))
    return {
        "rc": proc.returncode,
        "stdout_tail": proc.stdout.strip().splitlines()[-4:],
        "stderr_tail": proc.stderr.strip().splitlines()[-4:],
        "fpks": [p.name for p in fpks],
    }


def run_new_build(
    packager_bin: Path,
    *,
    repo: Path,
    arch: str,
    out_dir: Path | None,
    profile: str = "legacy-python",
    app_tgz_out: Path | None = None,
    binary: Path | None = None,
    scripts: Path | None = None,
    env: dict[str, str] | None = None,
    check: bool = True,
) -> subprocess.CompletedProcess[str]:
    args = [
        str(packager_bin),
        "build",
        "--repo",
        str(repo),
        "--profile",
        profile,
        "--arch",
        arch,
    ]
    if out_dir is not None:
        args += ["--out-dir", str(out_dir)]
    if app_tgz_out is not None:
        args += ["--app-tgz-out", str(app_tgz_out)]
    if binary is not None:
        args += ["--binary", str(binary)]
    if scripts is not None:
        args += ["--scripts", str(scripts)]
    proc = _run(args, env=env, timeout=300)
    if check and proc.returncode != 0:
        raise RuntimeError(
            f"fpk-packager failed (exit {proc.returncode}): {' '.join(args)}\n"
            f"stdout: {proc.stdout}\nstderr: {proc.stderr}"
        )
    return proc


def _convert_to_crlf(path: Path) -> None:
    data = path.read_bytes().replace(b"\r\n", b"\n").replace(b"\r", b"\n")
    path.write_bytes(data.replace(b"\n", b"\r\n"))


def _make_fake_binary(path: Path) -> bytes:
    payload = b"\x7fELF\x02\x01\x01\x00" + bytes(range(256)) * 32
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(payload)
    return payload


def _text_entries_have_cr(pkg: rawtar.Package) -> list[str]:
    hits: list[str] = []
    text_suffixes = (".py", ".sh", "ui/config", "config.example.json")
    for entry in pkg.outer:
        if (
            entry.name == "manifest" or entry.name.startswith(("cmd/", "config/"))
        ) and b"\r" in entry.data:
            hits.append(f"outer:{entry.name}")
    for entry in pkg.app or []:
        if (
            entry.canonical_name.endswith(text_suffixes)
            or entry.canonical_name.endswith("/main.py")
        ) and b"\r" in entry.data:
            hits.append(f"app:{entry.canonical_name}")
    return hits


def _scan_package_for_token(pkg: rawtar.Package, token: bytes) -> list[str]:
    hits: list[str] = []
    for entry in pkg.outer:
        if token in entry.data:
            hits.append(f"outer:{entry.name}")
        if entry.canonical_name.endswith("config.json"):
            hits.append(f"outer-name:{entry.name}")
    for entry in pkg.app or []:
        if token in entry.data:
            hits.append(f"app:{entry.canonical_name}")
        if entry.canonical_name.endswith("config.json"):
            hits.append(f"app-name:{entry.canonical_name}")
    # Also scan decompressed app.tgz bytes directly for token leakage.
    if token in pkg.app_tgz_bytes:
        hits.append("outer:app.tgz-bytes")
    return hits


def _find_bash() -> str | None:
    found = shutil.which("bash")
    if found:
        return found
    if os.name == "nt":
        for candidate in (
            Path(r"C:\Program Files\Git\bin\bash.exe"),
            Path(r"C:\Program Files\Git\usr\bin\bash.exe"),
        ):
            if candidate.is_file():
                return str(candidate)
    return None


def _no_python_env(bash_path: str | None) -> tuple[dict[str, str], str]:
    env = dict(os.environ)
    entries: list[str] = []
    if os.name == "nt":
        if bash_path:
            git_root = Path(bash_path).resolve()
            # bash lives in Git/usr/bin or Git/bin; keep Git usr/bin for POSIX tools.
            for parent in git_root.parents:
                usr_bin = parent / "usr" / "bin"
                if usr_bin.is_dir():
                    entries.append(str(usr_bin))
                    break
            entries.append(str(git_root.parent))
        cargo = shutil.which("cargo")
        if cargo:
            entries.append(str(Path(cargo).parent))
        entries.extend([r"C:\Windows\system32", r"C:\Windows"])
    else:
        entries.extend(["/usr/bin", "/bin"])
        cargo = shutil.which("cargo")
        if cargo:
            entries.append(str(Path(cargo).parent))
    env["PATH"] = os.pathsep.join(dict.fromkeys(entries))
    return env, env["PATH"]


def _clean_env_for_binary() -> dict[str, str]:
    env: dict[str, str] = {}
    if os.name == "nt":
        for key in ("SystemRoot", "SYSTEMROOT", "COMSPEC", "TEMP", "TMP"):
            if key in os.environ:
                env[key] = os.environ[key]
    env["PATH"] = ""
    return env


def _sanitize(value: Any, replacements: list[tuple[str, str]]) -> Any:
    if isinstance(value, str):
        out = value
        for needle, repl in replacements:
            if not needle:
                continue
            out = out.replace(needle, repl)
            out = out.replace(needle.replace("\\", "/"), repl)
            out = out.replace(needle.replace("/", "\\"), repl)
        return out
    if isinstance(value, list):
        return [_sanitize(item, replacements) for item in value]
    if isinstance(value, dict):
        return {key: _sanitize(item, replacements) for key, item in value.items()}
    return value



def _python_bash_path() -> str:
    exe = sys.executable
    if os.name == "nt" and shutil.which("cygpath"):
        proc = _run(["cygpath", "-u", exe])
        if proc.returncode == 0 and proc.stdout.strip():
            return proc.stdout.strip()
    return exe


def _stage_cmd_scripts(rust_pkg: rawtar.Package, dest: Path) -> Path:
    dest.mkdir(parents=True, exist_ok=True)
    outer = rust_pkg.outer_map()
    for name in verify.CMD_SCRIPTS:
        entry = outer.get(f"cmd/{name}")
        if entry is None:
            raise RuntimeError(f"rust package missing cmd/{name}")
        target = dest / name
        target.write_bytes(entry.data)
        target.chmod(0o755)
    return dest


def _run_lifecycle_behavior(
    bash_path: str | None, stage_dir: Path, python_bin: str
) -> dict[str, Any]:
    if not bash_path:
        return {
            "ok": False,
            "skipped": True,
            "reason": "bash unavailable",
        }
    script = Path(__file__).resolve().parent / "lifecycle_behavior.sh"
    proc = _run(
        [bash_path, str(script), str(stage_dir), python_bin],
        cwd=REPO_ROOT,
        timeout=240,
    )
    pass_count = sum(1 for line in proc.stdout.splitlines() if line.startswith("PASS:"))
    fail_lines = [line for line in proc.stdout.splitlines() if line.startswith("FAIL:")]
    skipped = proc.returncode == 77 or "SKIP:" in proc.stdout.splitlines()[:1]
    ok = (
        proc.returncode == 0
        and "RESULT: PASS" in proc.stdout
        and not fail_lines
        and pass_count > 0
    )
    return {
        "ok": ok,
        "skipped": skipped,
        "exit_code": proc.returncode,
        "pass_count": pass_count,
        "fail_count": len(fail_lines),
        "fail_lines": fail_lines[:8],
        "stdout_tail": proc.stdout.strip().splitlines()[-4:],
        "stderr_tail": proc.stderr.strip().splitlines()[-3:],
    }


def _run_lifecycle_negative_controls(
    *,
    old_outer: dict[str, rawtar.RawTarEntry],
    rust_outer: dict[str, rawtar.RawTarEntry],
    stage_dir: Path,
    work_root: Path,
    bash_path: str | None,
    python_bin: str,
    behavior_passed: bool,
) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []

    def clone_outer() -> dict[str, rawtar.RawTarEntry]:
        return dict(rust_outer)

    def replace_script(
        outer: dict[str, rawtar.RawTarEntry], name: str, old: bytes, new: bytes
    ) -> bool:
        entry = outer.get(name)
        if entry is None or old not in entry.data:
            return False
        data = entry.data.replace(old, new, 1)
        outer[name] = dataclasses.replace(entry, data=data, size=len(data))
        return True

    def append_script(
        outer: dict[str, rawtar.RawTarEntry], name: str, extra: bytes
    ) -> None:
        entry = outer[name]
        data = entry.data.rstrip(b"\n") + b"\n" + extra + b"\n"
        outer[name] = dataclasses.replace(entry, data=data, size=len(data))

    def static_case(
        name: str,
        mutate: Any,
        expected: list[str],
    ) -> None:
        outer = clone_outer()
        mutate(outer)
        result = verify.check_lifecycle_scripts(
            outer, old_outer, require_rust_markers=True, bash_path=None
        )
        errors = result["errors"]
        matched = [err for err in errors if any(tok in err for tok in expected)]
        restored = verify.check_lifecycle_scripts(
            rust_outer, old_outer, require_rust_markers=True, bash_path=None
        )
        cases.append(
            {
                "name": name,
                "category": "lifecycle_static",
                "caught": bool(matched),
                "expected": expected,
                "errors_sample": errors[:3],
                "restored_ok": bool(restored["ok"]),
                "restored_errors": restored["errors"][:2],
            }
        )

    static_case(
        "lifecycle_inject_pkill_main",
        lambda o: append_script(o, "cmd/main", b'pkill -TERM -f "guangyapan-rs" || true'),
        ["broadcast", "pkill"],
    )
    static_case(
        "lifecycle_inject_fuser_uninstall",
        lambda o: append_script(o, "cmd/uninstall_init", b"fuser -k 8998/tcp || true"),
        ["fuser", "broadcast"],
    )
    static_case(
        "lifecycle_strip_trailing_lf",
        lambda o: replace_script(o, "cmd/config_init", b"exit 0\n", b"exit 0"),
        ["single LF"],
    )
    static_case(
        "lifecycle_weaken_exact_exe_equality",
        lambda o: replace_script(
            o, "cmd/main", b'[ "$exe" = "$SERVICE_BIN" ]', b'[ -n "$exe" ]'
        ),
        ["exact exe equality"],
    )
    static_case(
        "lifecycle_reintroduce_legacy_python_stop",
        lambda o: append_script(
            o, "cmd/main", b'pkill -9 -f "@appdata/guangyapan/main.py" || true'
        ),
        ["legacy guangyapan appid", "pkill"],
    )
    static_case(
        "lifecycle_skip_pidfile_validation",
        lambda o: replace_script(
            o, "cmd/main", b'find_service_pids "$pidfile_pid"', b'find_service_pids ""'
        ),
        ["pidfile validated"],
    )
    static_case(
        "lifecycle_remove_self_guard",
        lambda o: replace_script(o, "cmd/main", b'[ "$1" -eq "$$" ]', b'[ "$1" -eq 0 ]'),
        ["excludes own pid"],
    )
    static_case(
        "lifecycle_loosen_argv_index",
        lambda o: replace_script(o, "cmd/main", b'[ "$index" -eq 1 ]', b'[ "$index" -ge 1 ]'),
        ["argv[1]"],
    )
    static_case(
        "lifecycle_reintroduce_pgrep_f",
        lambda o: append_script(o, "cmd/uninstall_init", b"pgrep -f guangyapan-rs || true"),
        ["pgrep -f"],
    )

    # Behavioral negative control: loosen /proc/<pid>/exe matching to a
    # substring so the same-basename decoy would be killed; the behavior suite
    # must fail, and restoring the original script must make it pass again.
    behavior_control: dict[str, Any] = {
        "name": "lifecycle_behavior_loose_substring_match",
        "category": "lifecycle_behavior",
        "caught": False,
        "expected": ["decoy", "FAIL"],
        "restored_ok": None,
        "errors_sample": [],
    }
    if bash_path:
        mutated_dir = work_root / "behavior_neg_loose"
        shutil.copytree(stage_dir, mutated_dir)
        main_path = mutated_dir / "main"
        original_main = main_path.read_bytes()
        old_block = (
            b'            if [ "$exe" = "$SERVICE_BIN" ] || [ "$exe" = "$SERVICE_BIN_REAL" ]; then\n'
            b"                return 0\n"
            b"            fi"
        )
        new_block = (
            b'            case "$exe" in\n'
            b"                *guangyapan-rs*) return 0 ;;\n"
            b"            esac"
        )
        if old_block in original_main:
            main_path.write_bytes(original_main.replace(old_block, new_block, 1))
            proc = _run(
                [bash_path, str(Path(__file__).resolve().parent / "lifecycle_behavior.sh"), str(mutated_dir), python_bin],
                cwd=REPO_ROOT,
                timeout=240,
            )
            out = proc.stdout + "\n" + proc.stderr
            caught = proc.returncode != 0 and "decoy" in out.lower() and "FAIL" in proc.stdout
            behavior_control["caught"] = caught
            behavior_control["errors_sample"] = [
                line for line in proc.stdout.splitlines() if line.startswith("FAIL:")
            ][:3]
            main_path.write_bytes(original_main)
            behavior_control["restored_ok"] = (
                main_path.read_bytes() == original_main and behavior_passed
            )
            # Confirm the restored staged tree passes static verification.
            restored_stage_outer = clone_outer()
            restored_static = verify.check_lifecycle_scripts(
                restored_stage_outer, old_outer, require_rust_markers=True, bash_path=None
            )
            behavior_control["restored_ok"] = bool(
                behavior_control["restored_ok"] and restored_static["ok"]
            )
        else:
            behavior_control["errors_sample"] = ["mutation anchor not found"]
    else:
        behavior_control["restored_ok"] = None
    cases.append(behavior_control)

    restored_checked = sum(1 for c in cases if c.get("restored_ok") is not None)
    restored_ok = sum(1 for c in cases if c.get("restored_ok") is True)
    return {
        "ok": all(c.get("caught") for c in cases)
        and restored_checked == restored_ok,
        "total": len(cases),
        "caught": sum(1 for c in cases if c.get("caught")),
        "restore_checked": restored_checked,
        "restored_ok": restored_ok,
        "cases": cases,
    }


def run_audit() -> dict[str, Any]:
    temp_root = Path(tempfile.mkdtemp(prefix="gyp_b12_audit_"))
    report: dict[str, Any] = {
        "baseline": {},
        "environment": {},
        "parity": {},
        "determinism": {},
        "crlf_inputs": {},
        "cr_only_inputs": {},
        "config_isolation": {},
        "rust_profile": {},
        "lifecycle": {},
        "no_python": {},
        "output_paths": {},
        "compat_observations": [],
        "negative_controls": {},
        "unverified": [],
    }
    try:
        repo_manifest_text = (REPO_ROOT / "manifest").read_text(encoding="utf-8")
        repo_manifest_fields = verify.parse_repo_manifest(repo_manifest_text)
        version = repo_manifest_fields.get("version", "")
        report["baseline"] = {
            "head": _git(["rev-parse", "HEAD"]),
            "origin_main": _git(["rev-parse", "origin/main"]),
            "expected_main_ref": EXPECTED_MAIN_REF,
            "sealed_old_ref": _git(["rev-parse", "--short", SEALED_OLD_REF]),
            "origin_main_matches_expected": _git(["rev-parse", "origin/main"]).startswith(
                EXPECTED_MAIN_REF
            ),
            "repo_version": version,
        }
        report["environment"] = {
            "platform": platform.platform(),
            "python": sys.version.split()[0],
            "cargo": _run(["cargo", "--version"]).stdout.strip(),
            "rustc": _run(["rustc", "--version"]).stdout.strip(),
            "gzip": (_run(["gzip", "--version"]).stdout.splitlines() or [""])[0],
            "bash": (_run([_find_bash() or "bash", "--version"]).stdout.splitlines() or [""])[0],
            "node": (_run(["node", "--version"]).stdout.strip() if shutil.which("node") else None),
        }

        old_repo = materialize_ref(SEALED_OLD_REF, temp_root / "old_repo")
        # D25: the Rust profile now reads its independent manifest/ui metadata
        # from packaging/rust/; the sealed a422a06 tree predates that metadata.
        rust_meta_src = REPO_ROOT / "packaging" / "rust"
        if rust_meta_src.is_dir():
            shutil.copytree(
                rust_meta_src,
                old_repo / "packaging" / "rust",
                dirs_exist_ok=True,
            )
        rust_manifest_text = (
            REPO_ROOT / "packaging" / "rust" / "manifest"
        ).read_text(encoding="utf-8")
        rust_version = verify.parse_repo_manifest(rust_manifest_text).get("version", "")
        packager_bin = build_packager(temp_root)
        report["packager_binary"] = packager_bin.name

        # ---------------------------------------------------------- parity
        old_run_repo = temp_root / "old_run"
        shutil.copytree(old_repo, old_run_repo)
        old_build = run_old_build(old_run_repo, "all")
        report["determinism"]["old_build"] = old_build
        legacy_new: dict[str, tuple[Path, rawtar.Package, bytes]] = {}
        old_pkgs: dict[str, rawtar.Package] = {}
        for arch in ("x86_64", "arm"):
            old_fpk = old_run_repo / f"guangyapan-{version}-{arch}.fpk"
            new_out = temp_root / f"new_legacy_{arch}"
            app_tgz_out = temp_root / f"new_legacy_{arch}.app.tgz"
            proc = run_new_build(
                packager_bin,
                repo=old_repo,
                arch=arch,
                out_dir=new_out,
                app_tgz_out=app_tgz_out,
            )
            new_fpk = new_out / f"guangyapan-{version}-{arch}.fpk"
            old_bytes = old_fpk.read_bytes()
            new_bytes = new_fpk.read_bytes()
            old_pkg = rawtar.parse_package(old_bytes)
            new_pkg = rawtar.parse_package(new_bytes)
            old_pkgs[arch] = old_pkg
            legacy_new[arch] = (new_fpk, new_pkg, new_bytes)
            pair = verify.verify_legacy_pair(
                old_pkg, new_pkg, arch, repo_manifest_text
            )
            pair["build"] = {
                "old_rc": old_build["rc"],
                "new_stdout": proc.stdout.strip(),
                "new_rc": proc.returncode,
                "old_filename": old_fpk.name,
                "new_filename": new_fpk.name,
                "emitted_app_tgz_matches_embedded": app_tgz_out.read_bytes()
                == new_pkg.app_tgz_bytes,
                "new_fpk_sha256": verify.sha256(new_bytes),
                "old_fpk_sha256": verify.sha256(old_bytes),
            }
            if not pair["build"]["emitted_app_tgz_matches_embedded"]:
                pair["errors"].append(
                    "--app-tgz-out bytes differ from app.tgz embedded in FPK"
                )
                pair["ok"] = False
            report["parity"][arch] = pair

        # ---------------------------------------------- output path checks
        nested_out = temp_root / "nested" / "a" / "b"
        run_new_build(
            packager_bin, repo=old_repo, arch="all", out_dir=nested_out
        )
        all_names = sorted(p.name for p in nested_out.glob("*.fpk"))
        all_sha = {
            p.name: verify.sha256(p.read_bytes()) for p in nested_out.glob("*.fpk")
        }
        default_repo = temp_root / "default_out_repo"
        shutil.copytree(old_repo, default_repo)
        run_new_build(packager_bin, repo=default_repo, arch="x86_64", out_dir=None)
        default_files = sorted(
            p.name for p in default_repo.glob("guangyapan-*.fpk")
        )
        expected_names = [
            f"guangyapan-{version}-x86_64.fpk",
            f"guangyapan-{version}-arm.fpk",
        ]
        output_ok = (
            all_names == sorted(expected_names)
            and default_files == [expected_names[0]]
            and all_sha.get(expected_names[0])
            == verify.sha256(legacy_new["x86_64"][2])
            and all_sha.get(expected_names[1])
            == verify.sha256(legacy_new["arm"][2])
        )
        report["output_paths"] = {
            "ok": output_ok,
            "arch_all_names": all_names,
            "expected_names": sorted(expected_names),
            "nested_out_dir_created": nested_out.is_dir(),
            "default_out_dir_files": default_files,
            "nested_sha_matches_single_build": all_sha.get(expected_names[0])
            == verify.sha256(legacy_new["x86_64"][2]),
        }

        # ------------------------------------------------- determinism
        new_second = temp_root / "new_repeat"
        run_new_build(packager_bin, repo=old_repo, arch="x86_64", out_dir=new_second)
        new_second_bytes = (
            new_second / f"guangyapan-{version}-x86_64.fpk"
        ).read_bytes()
        old_repeat_repo = temp_root / "old_repeat"
        shutil.copytree(old_repo, old_repeat_repo)
        run_old_build(old_repeat_repo, "x86_64")
        old_repeat_bytes = (
            old_repeat_repo / f"guangyapan-{version}-x86_64.fpk"
        ).read_bytes()
        old_first_bytes = (old_run_repo / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        report["determinism"].update(
            {
                "new_repeatable": new_second_bytes == legacy_new["x86_64"][2],
                "old_repeatable": old_repeat_bytes == old_first_bytes,
                "new_sha256": verify.sha256(legacy_new["x86_64"][2]),
                "old_sha256_first": verify.sha256(old_first_bytes),
                "old_sha256_second": verify.sha256(old_repeat_bytes),
                "note": "new tool fixes mtime=0 and deterministic order; legacy embeds build mtimes",
            }
        )

        # ------------------------------------------------------- CRLF
        crlf_repo = temp_root / "crlf_repo"
        shutil.copytree(old_repo, crlf_repo)
        crlf_targets = [
            "cmd/main",
            "cmd/install_callback",
            "ui/config",
            "guangyapan/ratelimit.py",
            "guangyapan/client.py",
            "config.example.json",
            "manifest",
        ]
        for rel in crlf_targets:
            _convert_to_crlf(crlf_repo / rel)
        crlf_old_run = temp_root / "crlf_old_run"
        shutil.copytree(crlf_repo, crlf_old_run)
        run_old_build(crlf_old_run, "x86_64")
        crlf_new_out = temp_root / "crlf_new"
        run_new_build(
            packager_bin, repo=crlf_repo, arch="x86_64", out_dir=crlf_new_out
        )
        crlf_old_pkg = rawtar.parse_package(
            (crlf_old_run / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        )
        crlf_new_pkg = rawtar.parse_package(
            (crlf_new_out / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        )
        crlf_pair = verify.verify_legacy_pair(
            crlf_old_pkg, crlf_new_pkg, "x86_64", repo_manifest_text
        )
        cr = _text_entries_have_cr(crlf_new_pkg)
        crlf_pair["errors"].extend(
            [f"CR leaked after CRLF input conversion: {hit}" for hit in cr]
        )
        crlf_pair["ok"] = crlf_pair["ok"] and not cr
        crlf_pair["converted_inputs"] = crlf_targets
        crlf_pair["cr_leaks"] = cr
        report["crlf_inputs"] = crlf_pair

        # ------------------------------------------- CR-only line endings
        cr_repo = temp_root / "cr_only_repo"
        shutil.copytree(old_repo, cr_repo)
        cr_expected = b"#!/bin/bash\necho cr-only\n"
        (cr_repo / "cmd" / "config_init").write_bytes(
            b"#!/bin/bash\recho cr-only\r"
        )
        cr_old_run = temp_root / "cr_old_run"
        shutil.copytree(cr_repo, cr_old_run)
        run_old_build(cr_old_run, "x86_64")
        cr_new_out = temp_root / "cr_new"
        run_new_build(packager_bin, repo=cr_repo, arch="x86_64", out_dir=cr_new_out)
        cr_old_pkg = rawtar.parse_package(
            (cr_old_run / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        )
        cr_new_pkg = rawtar.parse_package(
            (cr_new_out / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        )
        cr_pair = verify.verify_legacy_pair(
            cr_old_pkg, cr_new_pkg, "x86_64", repo_manifest_text
        )
        old_cmd = cr_old_pkg.outer_map().get("cmd/config_init")
        new_cmd = cr_new_pkg.outer_map().get("cmd/config_init")
        cr_ok = (
            cr_pair["ok"]
            and old_cmd is not None
            and old_cmd.data == cr_expected
            and new_cmd is not None
            and new_cmd.data == cr_expected
        )
        report["cr_only_inputs"] = {
            "ok": cr_ok,
            "old_cmd_config_init_repr": repr(old_cmd.data) if old_cmd else None,
            "new_cmd_config_init_repr": repr(new_cmd.data) if new_cmd else None,
            "expected_repr": repr(cr_expected),
            "pair_ok": cr_pair["ok"],
            "pair_errors": cr_pair["errors"],
        }

        # -------------------------------------------- config.json isolation
        secret_repo = temp_root / "secret_repo"
        shutil.copytree(old_repo, secret_repo)
        token = secrets.token_hex(24).encode()
        (secret_repo / "config.json").write_bytes(
            b'{"access_token":"' + token + b'"}\n'
        )
        (secret_repo / "guangyapan" / "config.json").write_bytes(
            b'{"refresh_token":"' + token + b'"}\n'
        )
        sec_out = temp_root / "secret_out"
        run_new_build(
            packager_bin, repo=secret_repo, arch="x86_64", out_dir=sec_out
        )
        sec_pkg = rawtar.parse_package(
            (sec_out / f"guangyapan-{version}-x86_64.fpk").read_bytes()
        )
        leaks = _scan_package_for_token(sec_pkg, token)
        cfg_example = sec_pkg.app_map().get("config.example.json")
        cfg_errors = verify.check_config_example(
            cfg_example.data if cfg_example else b"", "secret fixture"
        )
        sec_ok = not leaks and not cfg_errors
        report["config_isolation"] = {
            "ok": sec_ok,
            "leaks": leaks,
            "config_example_errors": cfg_errors,
            "config_json_entry_count": sum(
                1
                for entry in sec_pkg.outer + (sec_pkg.app or [])
                if entry.canonical_name.endswith("config.json")
            ),
        }

        # ------------------------------------------------- Rust profile
        fake_binary = temp_root / "fake" / "guangyapan-rs"
        binary_bytes = _make_fake_binary(fake_binary)
        rust_results: dict[str, Any] = {}
        for arch in ("x86_64", "arm"):
            rust_out = temp_root / f"rust_{arch}"
            rust_app_tgz = temp_root / f"rust_{arch}.app.tgz"
            proc = run_new_build(
                packager_bin,
                repo=old_repo,
                arch=arch,
                out_dir=rust_out,
                profile="rust",
                app_tgz_out=rust_app_tgz,
                binary=fake_binary,
                scripts=REPO_ROOT / RUST_SCRIPTS_REL,
            )
            rust_pkg = rawtar.parse_package(
                (rust_out / f"guangyapan-{rust_version}-{arch}.fpk").read_bytes()
            )
            rust_check = verify.verify_rust_package(
                rust_pkg,
                arch,
                binary_bytes,
                rust_manifest_text,
                old_pkgs[arch].manifest,
            )
            rust_check["stdout"] = proc.stdout.strip()
            rust_check["emitted_app_tgz_matches_embedded"] = (
                rust_app_tgz.read_bytes() == rust_pkg.app_tgz_bytes
            )
            if not rust_check["emitted_app_tgz_matches_embedded"]:
                rust_check["errors"].append(
                    "rust --app-tgz-out differs from embedded app.tgz"
                )
                rust_check["ok"] = False
            rust_results[arch] = rust_check
            if arch == "x86_64":
                report["rust_profile"]["x86_64_pkg"] = rust_pkg
        report["rust_profile"]["arches"] = rust_results
        rust_pkg_x86 = report["rust_profile"].pop("x86_64_pkg")

        # ---------------------------------------------------- lifecycle
        bash_path = _find_bash()
        legacy_outer = legacy_new["x86_64"][1].outer_map()
        old_outer = old_pkgs["x86_64"].outer_map()
        legacy_scripts = verify.check_lifecycle_scripts(
            legacy_outer,
            old_outer,
            require_rust_markers=False,
            bash_path=bash_path,
        )
        rust_scripts = verify.check_lifecycle_scripts(
            rust_pkg_x86.outer_map(),
            old_outer,
            require_rust_markers=True,
            bash_path=bash_path,
        )
        report["lifecycle"] = {
            "ok": legacy_scripts["ok"] and rust_scripts["ok"],
            "legacy_profile": legacy_scripts,
            "rust_profile": rust_scripts,
            "old_script_count": len(
                [name for name in old_outer if name.startswith("cmd/")]
            ),
        }
        stage_dir = _stage_cmd_scripts(
            rust_pkg_x86, temp_root / "rust_cmd_stage"
        )
        python_bin = _python_bash_path()
        behavior = _run_lifecycle_behavior(bash_path, stage_dir, python_bin)
        report["lifecycle"]["behavior"] = behavior
        lifecycle_controls = _run_lifecycle_negative_controls(
            old_outer=old_outer,
            rust_outer=rust_pkg_x86.outer_map(),
            stage_dir=stage_dir,
            work_root=temp_root / "lifecycle_controls",
            bash_path=bash_path,
            python_bin=python_bin,
            behavior_passed=bool(behavior.get("ok")),
        )
        report["lifecycle_negative_controls"] = lifecycle_controls

        # ---------------------------------------------------- no Python
        src_dir = REPO_ROOT / PACKAGER_CRATE_REL / "src"
        src_files = sorted(src_dir.glob("*.rs"))
        src_text = "\n".join(p.read_text(encoding="utf-8") for p in src_files)
        process_markers = [
            marker
            for marker in ("Command::new", "std::process::Command", "process::Command")
            if marker in src_text
        ]
        build_sh_text = (REPO_ROOT / LEGACY_BUILD_SCRIPT).read_text(encoding="utf-8")
        build_sh_markers = [
            marker
            for marker in ("python", "pip")
            if marker in build_sh_text.lower()
        ]
        empty_env = _clean_env_for_binary()
        no_py_out = temp_root / "no_py_out"
        no_py_proc = run_new_build(
            packager_bin,
            repo=old_repo,
            arch="x86_64",
            out_dir=no_py_out,
            env=empty_env,
            check=False,
        )
        no_py_fpk = no_py_out / f"guangyapan-{version}-x86_64.fpk"
        no_py_ok = (
            no_py_proc.returncode == 0
            and no_py_fpk.is_file()
            and verify.sha256(no_py_fpk.read_bytes())
            == verify.sha256(legacy_new["x86_64"][2])
        )

        sh_result: dict[str, Any] = {"ok": None, "detail": "not run"}
        if bash_path and shutil.which("cargo"):
            bundle = temp_root / "sh_bundle"
            shutil.copytree(
                REPO_ROOT / PACKAGER_CRATE_REL,
                bundle / PACKAGER_CRATE_REL,
                ignore=shutil.ignore_patterns("target"),
            )
            (bundle / "packaging").mkdir(parents=True, exist_ok=True)
            shutil.copy2(
                REPO_ROOT / LEGACY_BUILD_SCRIPT, bundle / LEGACY_BUILD_SCRIPT
            )
            sh_env, sh_path = _no_python_env(bash_path)
            probe = _run(
                [bash_path, "-c", "command -v python python3 pip || true"],
                env=sh_env,
            )
            probe_found = probe.stdout.strip()
            if probe_found:
                sh_result = {
                    "ok": None,
                    "detail": f"could not compose Python-free PATH; found: {probe_found}",
                    "path": sh_path,
                }
            else:
                out_dir = temp_root / "sh_out"
                build_proc = _run(
                    [
                        bash_path,
                        str(bundle / LEGACY_BUILD_SCRIPT),
                        "build",
                        "--repo",
                        str(old_repo),
                        "--profile",
                        "legacy-python",
                        "--arch",
                        "x86_64",
                        "--out-dir",
                        str(out_dir),
                    ],
                    env=sh_env,
                    timeout=600,
                )
                out_fpk = out_dir / f"guangyapan-{version}-x86_64.fpk"
                sh_ok = (
                    build_proc.returncode == 0
                    and out_fpk.is_file()
                    and verify.sha256(out_fpk.read_bytes())
                    == verify.sha256(legacy_new["x86_64"][2])
                )
                sh_result = {
                    "ok": sh_ok,
                    "python_resolvable": False,
                    "stdlib_build_rc": build_proc.returncode,
                    "output_sha_matches": out_fpk.is_file()
                    and verify.sha256(out_fpk.read_bytes())
                    == verify.sha256(legacy_new["x86_64"][2]),
                    "path_entries": len(sh_path.split(os.pathsep)),
                    "stderr_tail": build_proc.stderr.strip().splitlines()[-2:],
                }
        else:
            sh_result = {
                "ok": None,
                "detail": f"bash/cargo unavailable (bash={bash_path})",
            }
        no_python_ok = not process_markers and not build_sh_markers and no_py_ok
        if sh_result.get("ok") is False:
            no_python_ok = False
        report["no_python"] = {
            "ok": no_python_ok,
            "packager_source_files": len(src_files),
            "process_spawn_markers": process_markers,
            "build_fpk_sh_python_markers": build_sh_markers,
            "runtime_empty_path": {
                "ok": no_py_ok,
                "exit_code": no_py_proc.returncode,
                "stdout_tail": no_py_proc.stdout.strip().splitlines()[-1:],
                "stderr_tail": no_py_proc.stderr.strip().splitlines()[-1:],
                "sha_matches_baseline": no_py_ok,
            },
            "build_fpk_sh_without_python_in_path": sh_result,
        }

        # ------------------------------------- compatibility observations
        compat_cases = []
        for name, mutate, old_arch in (
            (
                "repo_manifest_missing",
                lambda repo: (repo / "manifest").unlink(),
                "x86_64",
            ),
            (
                "repo_manifest_missing_service_port",
                lambda repo: (repo / "manifest").write_text(
                    "\n".join(
                        line
                        for line in (repo / "manifest")
                        .read_text(encoding="utf-8")
                        .splitlines()
                        if not line.startswith("service_port=")
                    )
                    + "\n",
                    encoding="utf-8",
                ),
                "x86_64",
            ),
        ):
            case_repo = temp_root / f"compat_{name}"
            shutil.copytree(old_repo, case_repo)
            mutate(case_repo)
            old_case_run = temp_root / f"compat_old_{name}"
            shutil.copytree(case_repo, old_case_run)
            old_proc = run_old_build(old_case_run, old_arch)
            new_out = temp_root / f"compat_new_{name}"
            new_proc = run_new_build(
                packager_bin,
                repo=case_repo,
                arch=old_arch,
                out_dir=new_out,
                check=False,
            )
            compat_cases.append(
                {
                    "case": name,
                    "old_rc": old_proc["rc"],
                    "new_rc": new_proc.returncode,
                    "new_stderr_tail": new_proc.stderr.strip().splitlines()[-1:],
                    "new_error_mentions_manifest": "manifest" in new_proc.stderr.lower(),
                }
            )
        report["compat_observations"] = compat_cases

        # ----------------------------------------------- negative controls
        baseline_bytes = legacy_new["x86_64"][2]
        baseline_pkg = legacy_new["x86_64"][1]
        report["negative_controls"] = controls.run_controls(
            baseline_bytes=baseline_bytes,
            baseline_pkg=baseline_pkg,
            repo_manifest_text=repo_manifest_text,
            arch="x86_64",
            packager_bin=packager_bin,
            fixture_repo=old_repo,
            work_root=temp_root / "controls",
        )

        report["unverified"] = [
            "Windows host only: no Linux/fnOS execution of cmd/* (install/upgrade/uninstall, TRIM_* paths, useradd, fuser, pkill, chown, systemctl, bash /dev/tcp probe).",
            "No Linux ELF or aarch64 cross build of guangyapan-rs; rust profile payload uses a synthetic ELF-magic stand-in binary, while lifecycle behavior uses a mock listener + copied host executable under Git Bash /proc, not a real fnOS/Linux ELF service.",
            "Python absence was simulated by removing Python from PATH (runtime binary and build_fpk.sh); the host still has Python installed and build_fpk.sh still requires cargo/rustc.",
            "Legacy os.walk entry ordering is filesystem dependent; outer order equality was observed on this Windows NTFS fixture only, not on Linux ext4/btrfs.",
            "fnOS application center behaviour (signed package confirmation, 10236 update flow, micro-app desktop launch) not exercised.",
            "gzip uses stored (uncompressed) DEFLATE blocks in the new tool; size/performance and large-file memory behaviour not validated as production-equivalent.",
            "Legacy verify_frontend_javascript() node gate is absent from the new packager; old CLI run exercised node here, new tool did not.",
        ]

        # ----------------------------------------------------- summary
        parity_ok = all(
            report["parity"].get(arch, {}).get("ok") for arch in ("x86_64", "arm")
        )
        rust_ok = all(
            entry.get("ok") for entry in report["rust_profile"]["arches"].values()
        )
        summary = {
            "parity_ok": parity_ok,
            "outer_entries": {
                arch: report["parity"][arch].get("structure", {}).get("outer_entries")
                for arch in ("x86_64", "arm")
            },
            "app_entries_legacy": {
                arch: report["parity"][arch].get("structure", {}).get("app_entries")
                for arch in ("x86_64", "arm")
            },
            "manifest_fields": {
                arch: report["parity"][arch]
                .get("manifest", {})
                .get("check", {})
                .get("field_count")
                for arch in ("x86_64", "arm")
            },
            "manifest_byte_equal_to_legacy": {
                arch: report["parity"][arch]
                .get("manifest", {})
                .get("bytes_equal")
                for arch in ("x86_64", "arm")
            },
            "inner_order_equal_to_legacy": report["parity"]["x86_64"]
            .get("structure", {})
            .get("app_order_equal"),
            "outer_order_equal_to_legacy": report["parity"]["x86_64"]
            .get("structure", {})
            .get("outer_order_equal"),
            "new_mtimes": report["parity"]["x86_64"]
            .get("structure", {})
            .get("new_mtimes"),
            "old_nonzero_mtime_entries": report["parity"]["x86_64"]
            .get("structure", {})
            .get("old_nonzero_mtime_entries"),
            "crlf_inputs_ok": report["crlf_inputs"].get("ok"),
            "cr_only_inputs_ok": report["cr_only_inputs"].get("ok"),
            "config_isolation_ok": report["config_isolation"].get("ok"),
            "rust_profile_ok": rust_ok,
            "rust_payload_entries": report["rust_profile"]["arches"]
            .get("x86_64", {})
            .get("app_entries"),
            "lifecycle_ok": report["lifecycle"].get("ok"),
            "lifecycle_check_count": (
                report["lifecycle"]["legacy_profile"]["check_count"]
                + report["lifecycle"]["rust_profile"]["check_count"]
            ),
            "lifecycle_behavior_ok": report["lifecycle"].get("behavior", {}).get("ok"),
            "lifecycle_behavior_pass_count": report["lifecycle"].get("behavior", {}).get("pass_count"),
            "lifecycle_negative_controls_total": report.get("lifecycle_negative_controls", {}).get("total"),
            "lifecycle_negative_controls_caught": report.get("lifecycle_negative_controls", {}).get("caught"),
            "lifecycle_restore_checked": report.get("lifecycle_negative_controls", {}).get("restore_checked"),
            "lifecycle_restored_ok": report.get("lifecycle_negative_controls", {}).get("restored_ok"),
            "no_python_ok": report["no_python"].get("ok"),
            "output_paths_ok": report["output_paths"].get("ok"),
            "negative_controls_total": report["negative_controls"].get("total"),
            "negative_controls_caught": report["negative_controls"].get("caught"),
            "restore_checked": report["negative_controls"].get("restore_checked"),
            "restored_ok": report["negative_controls"].get("restored_ok"),
        }
        report["summary"] = summary
        report["ok"] = (
            bool(
                parity_ok
                and report["crlf_inputs"].get("ok")
                and report["cr_only_inputs"].get("ok")
                and report["config_isolation"].get("ok")
                and rust_ok
                and report["lifecycle"].get("ok")
                and report["lifecycle"].get("behavior", {}).get("ok")
                and report.get("lifecycle_negative_controls", {}).get("ok")
                and report["no_python"].get("ok")
                and report["output_paths"].get("ok")
                and report["negative_controls"].get("ok")
            )
        )
    finally:
        shutil.rmtree(temp_root, ignore_errors=True)
    replacements = [
        (str(temp_root), "<TMP>"),
        (str(REPO_ROOT), "<REPO>"),
        (str(Path.home()), "<HOME>"),
    ]
    return _sanitize(report, replacements)
