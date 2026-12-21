"""Negative controls proving the packaging parity assertions catch real faults.

Each control mutates a known-good legacy FPK in a specific way and requires the
comparator to report the corresponding diff. Packager-level controls check that
missing inputs fail loudly instead of producing a partial package.
"""

from __future__ import annotations

import dataclasses
import shutil
import sys
import tempfile
from pathlib import Path
from typing import Any

from . import harness, reference
from .reference import FpkView, RawEntry, read_fpk, to_raw, write_fpk, write_tgz


def _reload_fpk(outer_raw: dict[str, RawEntry], work_root: Path, name: str) -> FpkView:
    target = work_root / f"{name}.fpk"
    target.write_bytes(write_fpk(outer_raw))
    return read_fpk(target)


def _replace_app_tgz(
    outer_raw: dict[str, RawEntry], app_raw: dict[str, RawEntry]
) -> None:
    app_entry = outer_raw["app.tgz"]
    outer_raw["app.tgz"] = dataclasses.replace(app_entry, data=write_tgz(app_raw))


def _app_raw(view: FpkView) -> dict[str, RawEntry]:
    assert view.app is not None and view.app_blobs is not None
    app_raw: dict[str, RawEntry] = {}
    for name, entry in view.app.items():
        app_raw[name] = RawEntry(
            name=name,
            kind=entry.kind,
            mode=entry.mode,
            uid=entry.uid,
            gid=entry.gid,
            uname=entry.uname,
            gname=entry.gname,
            data=view.app_blobs.get(name, b""),
        )
    return app_raw


def _comparator_controls(
    reference_view: FpkView, work_root: Path
) -> list[dict[str, object]]:
    results: list[dict[str, object]] = []
    version = reference.parse_manifest_fields(reference_view.manifest)["version"]
    manifest_field = b'service_port="8998"\n'

    def record(name: str, expected: str, mutated: FpkView) -> None:
        diffs = reference.diff_fpk(reference_view, mutated)
        caught = any(expected in item for item in diffs)
        results.append(
            {
                "name": name,
                "expected": expected,
                "caught": caught,
                "diffs": diffs[:6],
            }
        )

    # 1. Missing outer file.
    outer = to_raw(reference_view)
    outer.pop("cmd/upgrade_init")
    record(
        "missing_outer_file",
        "missing entry: cmd/upgrade_init",
        _reload_fpk(outer, work_root, "missing_outer"),
    )

    # 2. Missing payload file.
    outer = to_raw(reference_view)
    app_raw = _app_raw(reference_view)
    app_raw.pop("guangyapan/web_server.py")
    _replace_app_tgz(outer, app_raw)
    record(
        "missing_app_file",
        "app.tgz: missing entry: guangyapan/web_server.py",
        _reload_fpk(outer, work_root, "missing_app"),
    )

    # 3. Wrong executable permission in outer cmd/.
    outer = to_raw(reference_view)
    outer["cmd/main"] = dataclasses.replace(outer["cmd/main"], mode=0o644)
    record(
        "changed_cmd_permission",
        "mode mismatch for cmd/main",
        _reload_fpk(outer, work_root, "cmd_mode"),
    )

    # 4. Wrong executable permission in payload.
    outer = to_raw(reference_view)
    app_raw = _app_raw(reference_view)
    app_raw["guangyapan/client.py"] = dataclasses.replace(
        app_raw["guangyapan/client.py"], mode=0o644
    )
    _replace_app_tgz(outer, app_raw)
    record(
        "changed_payload_permission",
        "app.tgz: mode mismatch for guangyapan/client.py",
        _reload_fpk(outer, work_root, "payload_mode"),
    )

    # 5. Wrong ownership metadata.
    outer = to_raw(reference_view)
    outer["icon.png"] = dataclasses.replace(
        outer["icon.png"], uid=1000, gid=1000, uname="user", gname="user"
    )
    record(
        "changed_owner",
        "owner mismatch for icon.png",
        _reload_fpk(outer, work_root, "owner"),
    )

    # 6. CRLF leaked into payload text.
    outer = to_raw(reference_view)
    app_raw = _app_raw(reference_view)
    ui_config = app_raw["ui/config"]
    app_raw["ui/config"] = dataclasses.replace(
        ui_config, data=ui_config.data.replace(b"\n", b"\r\n")
    )
    _replace_app_tgz(outer, app_raw)
    record(
        "crlf_in_payload",
        "app.tgz: content mismatch for ui/config",
        _reload_fpk(outer, work_root, "crlf_app"),
    )

    # 7. CRLF leaked into outer cmd script.
    outer = to_raw(reference_view)
    main_script = outer["cmd/main"]
    outer["cmd/main"] = dataclasses.replace(
        main_script, data=main_script.data.replace(b"\n", b"\r\n")
    )
    record(
        "crlf_in_cmd_script",
        "content mismatch for cmd/main",
        _reload_fpk(outer, work_root, "crlf_cmd"),
    )

    # 8. Wrong manifest version.
    outer = to_raw(reference_view)
    manifest = outer["manifest"]
    old = f'version="{version}"'.encode()
    outer["manifest"] = dataclasses.replace(
        manifest, data=manifest.data.replace(old, b'version="9.9.9"')
    )
    record(
        "wrong_manifest_version",
        f"manifest: value mismatch for version: expected '{version}', got '9.9.9'",
        _reload_fpk(outer, work_root, "manifest_version"),
    )

    # 9. Wrong manifest platform/arch mapping.
    outer = to_raw(reference_view)
    manifest = outer["manifest"]
    outer["manifest"] = dataclasses.replace(
        manifest, data=manifest.data.replace(b'platform="x86"', b'platform="arm"')
    )
    record(
        "wrong_manifest_platform",
        "manifest: value mismatch for platform",
        _reload_fpk(outer, work_root, "manifest_platform"),
    )

    # 10. Manifest missing a required field.
    outer = to_raw(reference_view)
    manifest = outer["manifest"]
    outer["manifest"] = dataclasses.replace(
        manifest, data=manifest.data.replace(manifest_field, b"")
    )
    record(
        "missing_manifest_field",
        "manifest: missing field: service_port",
        _reload_fpk(outer, work_root, "manifest_missing"),
    )

    # 11. Unexpected payload entry (e.g. stray build artefact).
    outer = to_raw(reference_view)
    app_raw = _app_raw(reference_view)
    app_raw["guangyapan/__pycache__/web_server.cpython-312.pyc"] = RawEntry(
        name="guangyapan/__pycache__/web_server.cpython-312.pyc",
        kind="file",
        mode=0o644,
        uid=0,
        gid=0,
        uname="root",
        gname="root",
        data=b"stray",
    )
    _replace_app_tgz(outer, app_raw)
    record(
        "unexpected_app_entry",
        "app.tgz: unexpected entry: guangyapan/__pycache__/web_server.cpython-312.pyc",
        _reload_fpk(outer, work_root, "extra_app"),
    )

    # 12. Outer app.tgz permission drift.
    outer = to_raw(reference_view)
    outer["app.tgz"] = dataclasses.replace(outer["app.tgz"], mode=0o755)
    record(
        "changed_app_tgz_permission",
        "outer app.tgz mode mismatch: expected 0o644, got 0o755",
        _reload_fpk(outer, work_root, "app_tgz_mode"),
    )

    return results


def _packager_controls(work_root: Path) -> list[dict[str, object]]:
    results: list[dict[str, object]] = []

    def record(name: str, expected: str, passed: bool, detail: str) -> None:
        results.append(
            {
                "name": name,
                "expected": expected,
                "caught": passed,
                "detail": detail,
            }
        )

    base_fixture = harness.make_fixture(work_root / "base_fixture")
    version = harness.read_manifest_version(base_fixture)

    missing_icon_fixture = harness.copy_fixture(base_fixture, work_root / "no_icon")
    (missing_icon_fixture / "icon.png").unlink()
    result = harness.build_new(
        missing_icon_fixture,
        "x86_64",
        work_root / "no_icon_out",
        app_tgz_out=work_root / "no_icon_out" / "app.tgz",
        check=False,
    )
    record(
        "missing_icon_input",
        "non-zero exit mentioning official icon",
        result.returncode != 0 and "icon" in result.stderr.lower(),
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    missing_source_fixture = harness.copy_fixture(
        base_fixture, work_root / "no_web_server"
    )
    (missing_source_fixture / "guangyapan" / "web_server.py").unlink()
    result = harness.build_new(
        missing_source_fixture,
        "x86_64",
        work_root / "no_web_out",
        app_tgz_out=work_root / "no_web_out" / "app.tgz",
        check=False,
    )
    record(
        "missing_legacy_payload_source",
        "non-zero exit mentioning web_server.py",
        result.returncode != 0 and "web_server.py" in result.stderr,
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    result = harness.build_new(
        base_fixture,
        "x86_64",
        work_root / "rust_no_binary_out",
        profile="rust",
        scripts=harness.RUST_CMD_DIR,
        check=False,
    )
    record(
        "rust_profile_without_binary",
        "non-zero exit mentioning --binary",
        result.returncode != 0 and "--binary" in result.stderr,
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    result = harness.build_new(
        base_fixture,
        "x86_64",
        work_root / "rust_bad_binary_out",
        profile="rust",
        binary=work_root / "does-not-exist-guangyapan-rs",
        scripts=harness.RUST_CMD_DIR,
        check=False,
    )
    record(
        "rust_profile_missing_binary_file",
        "non-zero exit mentioning missing Rust build artifact",
        result.returncode != 0 and "missing Rust build artifact" in result.stderr,
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    anomaly_fixture = harness.copy_fixture(base_fixture, work_root / "no_cmd")
    shutil.rmtree(anomaly_fixture / "cmd")
    result = harness.build_new(
        anomaly_fixture,
        "x86_64",
        work_root / "no_cmd_out",
        app_tgz_out=work_root / "no_cmd_out" / "app.tgz",
        check=False,
    )
    record(
        "missing_cmd_directory",
        "non-zero exit mentioning missing cmd directory",
        result.returncode != 0 and "cmd directory" in result.stderr,
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    # Sanity: with a valid fixture the same invocation succeeds and names the version.
    ok_out = work_root / "base_ok_out"
    result = harness.build_new(
        base_fixture,
        "x86_64",
        ok_out,
        app_tgz_out=ok_out / "app.tgz",
        check=False,
    )
    expected_path = harness.fpk_path(ok_out, version, "x86_64")
    record(
        "baseline_fixture_succeeds",
        "exit 0 and versioned FPK written",
        result.returncode == 0 and expected_path.is_file(),
        f"exit={result.returncode} stderr={result.stderr.strip()}",
    )

    return results


def run_all(work_root: str | Path | None = None) -> dict[str, Any]:
    if work_root is None:
        with tempfile.TemporaryDirectory(prefix="gyp_pkg_neg_") as temp_dir:
            return run_all(Path(temp_dir))
    work_root = Path(work_root)
    work_root.mkdir(parents=True, exist_ok=True)
    fixture = harness.make_fixture(work_root / "fixture")
    legacy_fpk = harness.run_legacy(fixture, "x86_64")
    reference_view = read_fpk(legacy_fpk)
    (work_root / "mutated").mkdir(parents=True, exist_ok=True)
    comparator = _comparator_controls(reference_view, work_root / "mutated")
    packager = _packager_controls(work_root / "packager")
    ok = all(item["caught"] for item in comparator) and all(
        item["caught"] for item in packager
    )
    return {
        "ok": ok,
        "comparator_controls": comparator,
        "packager_controls": packager,
    }


def main() -> int:
    report = run_all()
    for section in ("comparator_controls", "packager_controls"):
        print(f"== {section} ==")
        for item in report[section]:
            status = "CAUGHT" if item["caught"] else "MISSED"
            print(f"[{status}] {item['name']}: expected {item['expected']}")
            if not item["caught"]:
                print(f"    detail: {item.get('detail') or item.get('diffs')}")
    print(f"negative controls ok={report['ok']}")
    return 0 if report["ok"] else 1


if __name__ == "__main__":
    sys.exit(main())
