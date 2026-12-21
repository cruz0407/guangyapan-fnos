"""Independent fault-injection controls for the B12 packaging audit.

Each control injects exactly one defect into a known-good package or input
tree, requires the audit verifier/packager to catch it, and (where the defect is
reversible) checks that restoring the original value makes the verifier pass
again. Categories: truncation, missing entries/inputs, mode/owner drift,
manifest corruption, CRLF leakage, and output-path expectations.
"""

from __future__ import annotations

import dataclasses
import shutil
import subprocess
from collections.abc import Callable
from pathlib import Path
from typing import Any

from . import rawtar, verify
from .rawtar import Package, RawTarEntry


def _replace_outer(
    name: str, **changes: Any
) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
    def mutate(entries: list[RawTarEntry]) -> list[RawTarEntry]:
        out = []
        for entry in entries:
            if entry.canonical_name == name:
                new_entry = dataclasses.replace(entry, **changes)
                if "data" in changes:
                    new_entry = dataclasses.replace(new_entry, size=len(changes["data"]))
                out.append(new_entry)
            else:
                out.append(entry)
        return out

    return mutate


def _replace_app(
    name: str, **changes: Any
) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
    return _replace_outer(name, **changes)


def _remove_entry(
    name: str,
) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
    def mutate(entries: list[RawTarEntry]) -> list[RawTarEntry]:
        return [e for e in entries if e.canonical_name != name]

    return mutate


def _swap_order(first: str, second: str) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
    def mutate(entries: list[RawTarEntry]) -> list[RawTarEntry]:
        names = [e.canonical_name for e in entries]
        if first not in names or second not in names:
            return entries
        i, j = names.index(first), names.index(second)
        out = list(entries)
        out[i], out[j] = out[j], out[i]
        return out

    return mutate


def _manifest_replace(old: bytes, new: bytes) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
    return _replace_outer("manifest", data=new)


def _to_crlf(data: bytes) -> bytes:
    return data.replace(b"\r\n", b"\n").replace(b"\r", b"\n").replace(b"\n", b"\r\n")


def _append_line(data: bytes, line: bytes) -> bytes:
    base = data if data.endswith(b"\n") else data + b"\n"
    return base + line + b"\n"


def _packager_case(
    *,
    name: str,
    fixture_repo: Path,
    work_root: Path,
    packager_bin: Path,
    prepare: Callable[[Path], None] | None,
    args_builder: Callable[[Path, Path], list[str]],
    expected: list[str],
) -> dict[str, Any]:
    case_dir = work_root / name
    case_dir.mkdir(parents=True, exist_ok=True)
    repo = case_dir / "repo"
    shutil.copytree(fixture_repo, repo)
    if prepare is not None:
        prepare(repo)
    out_dir = case_dir / "out"
    args = args_builder(repo, out_dir)
    proc = subprocess.run(
        [str(packager_bin), *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=120,
    )
    combined = (proc.stdout + "\n" + proc.stderr).lower()
    matched = [token for token in expected if token.lower() in combined]
    produced = list(out_dir.glob("*.fpk")) if out_dir.exists() else []
    if not out_dir.exists():
        produced = list(repo.glob("*.fpk"))
    caught = proc.returncode != 0 and bool(matched) and not produced
    return {
        "name": name,
        "category": "missing_input",
        "caught": caught,
        "exit_code": proc.returncode,
        "expected": expected,
        "matched": matched,
        "produced_files": [p.name for p in produced],
        "stderr_sample": proc.stderr.strip().splitlines()[-1:] or [],
    }


def run_controls(
    *,
    baseline_bytes: bytes,
    baseline_pkg: Package,
    repo_manifest_text: str,
    arch: str,
    packager_bin: Path,
    fixture_repo: Path,
    work_root: Path,
) -> dict[str, Any]:
    work_root.mkdir(parents=True, exist_ok=True)
    baseline_digest = verify.package_digest(baseline_pkg)
    baseline_sha = verify.sha256(baseline_bytes)
    results: list[dict[str, Any]] = []

    def record_package_case(
        *,
        name: str,
        category: str,
        candidate: bytes | None = None,
        expected: str,
        restore_bytes: Callable[[], bytes] | None = None,
    ) -> None:
        parse_error: str | None = None
        candidate_pkg: Package | None = None
        try:
            if candidate is None:
                raise AssertionError("candidate bytes missing")
            candidate_pkg = rawtar.parse_package(candidate)
        except rawtar.ArchiveError as exc:
            parse_error = str(exc)
        if parse_error is not None:
            errors = [f"ArchiveError: {parse_error}"]
        else:
            assert candidate_pkg is not None
            errors = verify.diff_against_baseline(baseline_pkg, candidate_pkg)
            if category == "manifest":
                errors.extend(
                    verify.check_manifest(
                        candidate_pkg.manifest, repo_manifest_text, arch
                    ).errors
                )
        matched = [error for error in errors if expected in error]
        caught = bool(matched)
        restored_ok: bool | None = None
        restored_errors: list[str] = []
        if restore_bytes is not None:
            restored = restore_bytes()
            try:
                restored_pkg = rawtar.parse_package(restored)
                restored_errors = verify.diff_against_baseline(
                    baseline_pkg, restored_pkg
                )
                digest_ok = verify.package_digest(restored_pkg) == baseline_digest
                if not digest_ok:
                    restored_errors.append("restored package digest differs from baseline")
                restored_ok = not restored_errors
            except rawtar.ArchiveError as exc:
                restored_errors = [f"ArchiveError: {exc}"]
                restored_ok = False
        results.append(
            {
                "name": name,
                "category": category,
                "caught": caught,
                "expected": expected,
                "matched": matched[:1],
                "errors_sample": errors[:3],
                "restored_ok": restored_ok,
                "restored_errors": restored_errors[:2],
            }
        )

    # --- Truncation / structural damage --------------------------------
    record_package_case(
        name="truncated_fpk_half",
        category="truncation",
        candidate=baseline_bytes[: len(baseline_bytes) // 2],
        expected="ArchiveError",
    )
    record_package_case(
        name="truncated_fpk_trailer_missing",
        category="truncation",
        candidate=baseline_bytes[:-8],
        expected="ArchiveError",
    )
    outer_map = baseline_pkg.outer_map()
    app_bytes = outer_map["app.tgz"].data
    truncated = rawtar.rewrite_package(
        baseline_bytes,
        outer_mutator=_replace_outer("app.tgz", data=app_bytes[: len(app_bytes) // 2]),
    )
    record_package_case(
        name="truncated_inner_app_tgz",
        category="truncation",
        candidate=truncated,
        expected="ArchiveError",
    )
    raw_outer, _ = rawtar.gunzip_strict(baseline_bytes)
    no_end_blocks = rawtar.serialize_gzip(
        rawtar.serialize_tar(baseline_pkg.outer, include_end_blocks=False)
    )
    record_package_case(
        name="missing_tar_end_of_archive_blocks",
        category="truncation",
        candidate=no_end_blocks,
        expected="ArchiveError",
    )
    corrupt = bytearray(raw_outer)
    corrupt[148:156] = b"0000000\0"
    record_package_case(
        name="corrupt_tar_header_checksum",
        category="truncation",
        candidate=rawtar.serialize_gzip(bytes(corrupt)),
        expected="ArchiveError",
    )
    record_package_case(
        name="trailing_garbage_after_end_blocks",
        category="truncation",
        candidate=rawtar.serialize_gzip(raw_outer + b"GARBAGE" * 100),
        expected="ArchiveError",
    )

    # --- Missing outer / inner entries ---------------------------------
    def reinsert_mutator(
        baseline_entries: list[RawTarEntry], name: str
    ) -> Callable[[list[RawTarEntry]], list[RawTarEntry]]:
        baseline_order = [e.canonical_name for e in baseline_entries]
        baseline_by_name = {e.canonical_name: e for e in baseline_entries}

        def mutate(entries: list[RawTarEntry]) -> list[RawTarEntry]:
            current = {e.canonical_name: e for e in entries}
            out: list[RawTarEntry] = []
            for canonical in baseline_order:
                if canonical == name:
                    out.append(baseline_by_name[canonical])
                elif canonical in current:
                    out.append(current[canonical])
            for entry in entries:
                if entry.canonical_name not in baseline_order:
                    out.append(entry)
            return out

        return mutate

    for removed in ("cmd/upgrade_init", "config/privilege", "icon.png"):
        candidate = rawtar.rewrite_package(
            baseline_bytes, outer_mutator=_remove_entry(removed)
        )
        record_package_case(
            name=f"missing_outer_entry:{removed}",
            category="missing_entry",
            candidate=candidate,
            expected=f"missing entry: {removed}",
            restore_bytes=lambda removed=removed: rawtar.rewrite_package(
                baseline_bytes,
                outer_mutator=reinsert_mutator(baseline_pkg.outer, removed),
            ),
        )

    app_map = baseline_pkg.app_map()
    for removed in ("ui/images/16.png", "guangyapan/web_server.py", "cmd_not_here"):
        if removed not in app_map:
            continue
        candidate = rawtar.rewrite_package(
            baseline_bytes, app_mutator=_remove_entry(removed)
        )
        record_package_case(
            name=f"missing_app_entry:{removed}",
            category="missing_entry",
            candidate=candidate,
            expected=f"missing entry: {removed}",
            restore_bytes=lambda removed=removed: rawtar.rewrite_package(
                baseline_bytes,
                app_mutator=reinsert_mutator(baseline_pkg.app or [], removed),
            ),
        )

    # --- Permission / ownership drift ----------------------------------
    mode_cases = [
        ("outer_cmd_main_mode_0644", "outer", "cmd/main", {"mode": 0o644}),
        ("outer_cmd_dir_mode_0700", "outer", "cmd", {"mode": 0o700}),
        ("outer_app_tgz_mode_0755", "outer", "app.tgz", {"mode": 0o755}),
        (
            "inner_client_py_mode_0644",
            "app",
            "guangyapan/client.py",
            {"mode": 0o644},
        ),
        (
            "inner_ui_image_mode_0600",
            "app",
            "ui/images/icon.png",
            {"mode": 0o600},
        ),
        (
            "outer_icon_owner_1000",
            "outer",
            "icon.png",
            {"uid": 1000, "gid": 1000, "uname": "user", "gname": "user"},
        ),
        ("outer_manifest_mode_0755", "outer", "manifest", {"mode": 0o755}),
    ]
    for name, scope, entry_name, changes in mode_cases:
        if scope == "outer":
            candidate = rawtar.rewrite_package(
                baseline_bytes, outer_mutator=_replace_outer(entry_name, **changes)
            )

            def restore(
                entry_name: str = entry_name,
                changes: dict[str, Any] = changes,
            ) -> bytes:
                original = outer_map[entry_name]
                restored = {
                    **{k: getattr(original, k) for k in changes},
                    "data": original.data,
                }
                return rawtar.rewrite_package(
                    baseline_bytes,
                    outer_mutator=_replace_outer(entry_name, **restored),
                )
        else:
            candidate = rawtar.rewrite_package(
                baseline_bytes, app_mutator=_replace_app(entry_name, **changes)
            )

            def restore(
                entry_name: str = entry_name,
                changes: dict[str, Any] = changes,
            ) -> bytes:
                original = app_map[entry_name]
                restored = {
                    **{k: getattr(original, k) for k in changes},
                    "data": original.data,
                }
                return rawtar.rewrite_package(
                    baseline_bytes,
                    app_mutator=_replace_app(entry_name, **restored),
                )
        expected_token = (
            "owner mismatch" if "uid" in changes else "mode mismatch"
        ) + f" for {entry_name}"
        record_package_case(
            name=name,
            category="mode_or_owner",
            candidate=candidate,
            expected=expected_token,
            restore_bytes=restore,
        )

    # --- Manifest field faults -----------------------------------------
    manifest = baseline_pkg.manifest
    manifest_cases: list[tuple[str, bytes, str]] = [
        (
            "manifest_wrong_version",
            manifest.replace(b'version="1.2.19"', b'version="9.9.9"'),
            "version mismatch",
        ),
        (
            "manifest_wrong_platform",
            manifest.replace(b'platform="x86"', b'platform="arm"'),
            "platform mismatch",
        ),
        (
            "manifest_missing_service_port",
            manifest.replace(b'service_port="8998"\n', b""),
            "field order mismatch",
        ),
        (
            "manifest_crlf",
            _to_crlf(manifest),
            "manifest contains CR",
        ),
        (
            "manifest_changelog_prefix",
            manifest.replace(
                "[X86_64 架构] ".encode(), b""
            ),
            "changelog missing prefix",
        ),
        (
            "manifest_duplicate_field",
            _append_line(manifest, b'service_port="8998"'),
            "duplicate field",
        ),
    ]
    for name, new_manifest, expected in manifest_cases:
        candidate = rawtar.rewrite_package(
            baseline_bytes, outer_mutator=_manifest_replace(manifest, new_manifest)
        )
        record_package_case(
            name=name,
            category="manifest",
            candidate=candidate,
            expected=expected,
            restore_bytes=lambda: rawtar.rewrite_package(
                baseline_bytes, outer_mutator=_manifest_replace(manifest, manifest)
            ),
        )
    # Field order swap: manifest bytes differ from baseline already, but the
    # standalone manifest validator must also flag the order.
    swapped_lines = manifest.split(b"\n")
    order_error = False
    if len(swapped_lines) > 20:
        idx_m = next(
            i for i, line in enumerate(swapped_lines) if line.startswith(b"maintainer=")
        )
        idx_d = next(
            i for i, line in enumerate(swapped_lines) if line.startswith(b"distributor=")
        )
        swapped = list(swapped_lines)
        swapped[idx_m], swapped[idx_d] = swapped[idx_d], swapped[idx_m]
        swapped_manifest = b"\n".join(swapped)
        check = verify.check_manifest(swapped_manifest, repo_manifest_text, arch)
        order_error = any("field order mismatch" in err for err in check.errors)
        record_package_case(
            name="manifest_field_order_swapped",
            category="manifest",
            candidate=rawtar.rewrite_package(
                baseline_bytes,
                outer_mutator=_manifest_replace(manifest, swapped_manifest),
            ),
            expected="manifest bytes differ",
            restore_bytes=lambda: rawtar.rewrite_package(
                baseline_bytes, outer_mutator=_manifest_replace(manifest, manifest)
            ),
        )
    results.append(
        {
            "name": "manifest_validator_catches_order_swap",
            "category": "manifest",
            "caught": order_error,
            "expected": "field order mismatch",
            "matched": ["field order mismatch"] if order_error else [],
            "errors_sample": [],
        }
    )

    # --- CRLF leakage ---------------------------------------------------
    crlf_cases = [
        ("crlf_in_app_ui_config", "app", "ui/config"),
        ("crlf_in_outer_cmd_main", "outer", "cmd/main"),
        ("crlf_in_app_config_example", "app", "config.example.json"),
        ("crlf_in_app_client_py", "app", "guangyapan/client.py"),
    ]
    for name, scope, entry_name in crlf_cases:
        source = app_map[entry_name] if scope == "app" else outer_map[entry_name]
        mutator = _replace_app if scope == "app" else _replace_outer
        candidate = rawtar.rewrite_package(
            baseline_bytes,
            **{
                "app_mutator" if scope == "app" else "outer_mutator": mutator(
                    entry_name, data=_to_crlf(source.data)
                )
            },
        )
        record_package_case(
            name=name,
            category="crlf",
            candidate=candidate,
            expected="contains CR",
            restore_bytes=lambda scope=scope, entry_name=entry_name, source=source, mutator=mutator: rawtar.rewrite_package(
                baseline_bytes,
                **{
                    "app_mutator" if scope == "app" else "outer_mutator": mutator(
                        entry_name, data=source.data, size=source.size
                    )
                },
            ),
        )

    # --- Packager input failures (must fail loudly, no partial FPK) -----
    def no_ui_config(repo: Path) -> None:
        (repo / "ui" / "config").unlink()

    def no_web_server(repo: Path) -> None:
        (repo / "guangyapan" / "web_server.py").unlink()

    def no_icons(repo: Path) -> None:
        (repo / "icon.png").unlink()
        fallback = repo / "guangyapan_real_icon_256.png"
        if fallback.exists():
            fallback.unlink()

    def no_cmd_dir(repo: Path) -> None:
        shutil.rmtree(repo / "cmd")

    def no_manifest(repo: Path) -> None:
        (repo / "manifest").unlink()

    def no_scripts_dir(repo: Path) -> None:
        pass

    packager_controls = [
        _packager_case(
            name="input_missing_ui_config",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_ui_config,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "legacy-python",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["ui/config"],
        ),
        _packager_case(
            name="input_missing_web_server_py",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_web_server,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "legacy-python",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["web_server.py", "missing legacy payload source"],
        ),
        _packager_case(
            name="input_missing_icon",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_icons,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "legacy-python",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["icon"],
        ),
        _packager_case(
            name="input_missing_cmd_dir",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_cmd_dir,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "legacy-python",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["cmd"],
        ),
        _packager_case(
            name="input_missing_repo_manifest",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_manifest,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "legacy-python",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["manifest"],
        ),
        _packager_case(
            name="rust_profile_missing_binary_flag",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=None,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "rust",
                "--arch",
                "x86_64",
                "--out-dir",
                str(out),
            ],
            expected=["--binary"],
        ),
        _packager_case(
            name="rust_profile_missing_binary_path",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=None,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "rust",
                "--arch",
                "x86_64",
                "--binary",
                str(repo / "no-such-guangyapan-rs"),
                "--out-dir",
                str(out),
            ],
            expected=["missing rust build artifact", "no-such-guangyapan-rs"],
        ),
        _packager_case(
            name="rust_profile_missing_scripts_dir",
            fixture_repo=fixture_repo,
            work_root=work_root,
            packager_bin=packager_bin,
            prepare=no_scripts_dir,
            args_builder=lambda repo, out: [
                "build",
                "--repo",
                str(repo),
                "--profile",
                "rust",
                "--arch",
                "x86_64",
                "--binary",
                str(repo / "icon.png"),
                "--scripts",
                str(repo / "no-such-scripts"),
                "--out-dir",
                str(out),
            ],
            expected=["missing cmd directory", "cmd"],
        ),
    ]
    results.extend(packager_controls)

    baseline_pkg_ok = not verify.diff_against_baseline(baseline_pkg, baseline_pkg)
    baseline_sha_unchanged = verify.sha256(baseline_bytes) == baseline_sha

    def summarize(category: str) -> dict[str, Any]:
        subset = [r for r in results if r["category"] == category]
        return {
            "total": len(subset),
            "caught": sum(1 for r in subset if r.get("caught")),
            "restored_ok": sum(1 for r in subset if r.get("restored_ok") is True),
            "restore_checked": sum(
                1 for r in subset if r.get("restored_ok") is not None
            ),
        }

    by_category = {
        cat: summarize(cat)
        for cat in (
            "truncation",
            "missing_entry",
            "missing_input",
            "mode_or_owner",
            "manifest",
            "crlf",
        )
    }
    restore_ok = all(
        r.get("restored_ok") is True
        for r in results
        if r.get("restored_ok") is not None
    )
    return {
        "ok": all(r.get("caught") for r in results)
        and restore_ok
        and baseline_pkg_ok
        and baseline_sha_unchanged,
        "total": len(results),
        "caught": sum(1 for r in results if r.get("caught")),
        "restore_checked": sum(
            1 for r in results if r.get("restored_ok") is not None
        ),
        "restored_ok": sum(1 for r in results if r.get("restored_ok") is True),
        "baseline_self_ok": baseline_pkg_ok,
        "baseline_sha_unchanged": baseline_sha_unchanged,
        "by_category": by_category,
        "cases": results,
    }
