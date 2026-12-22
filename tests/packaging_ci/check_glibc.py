#!/usr/bin/env python3
"""Verify the maximum required GLIBC symbol version of a Linux ELF binary.

D25: fnOS is Debian 12 (glibc 2.36). Release binaries must not require any
`GLIBC_x.y` symbol version newer than 2.36. This script inspects the ELF with
`readelf --version-info` (preferred) or `objdump -T` and fails if the maximum
required GLIBC version exceeds the allowed bound.

It can also inspect the `guangyapan-rs` payload inside an FPK to make sure the
packaged binary is the same artifact that was checked.
"""

from __future__ import annotations

import argparse
import io
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from pathlib import Path

GLIBC_RE = re.compile(r"GLIBC_(\d+(?:\.\d+)*)")


def parse_version(text: str) -> tuple[int, ...]:
    return tuple(int(part) for part in text.split("."))


def glibc_versions(text: str) -> list[tuple[int, ...]]:
    """Extract all required GLIBC_x.y[.z] versions from readelf/objdump output."""
    versions: set[tuple[int, ...]] = set()
    for match in GLIBC_RE.finditer(text):
        versions.add(parse_version(match.group(1)))
    return sorted(versions)


def max_glibc_version(text: str) -> tuple[int, ...] | None:
    versions = glibc_versions(text)
    return versions[-1] if versions else None


def format_version(version: tuple[int, ...]) -> str:
    return ".".join(str(part) for part in version)


def _run_tool(tool: str, args: list[str], binary: Path) -> str:
    result = subprocess.run(
        [tool, *args, str(binary)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    if result.returncode != 0:
        raise RuntimeError(
            f"{tool} failed (exit {result.returncode}): {result.stderr.strip()}"
        )
    return result.stdout


def inspect_binary(
    binary: Path, *, tool: str | None = None
) -> tuple[tuple[int, ...], list[tuple[int, ...]], str]:
    """Return (max_version, all_versions, tool_used)."""
    if not binary.is_file():
        raise RuntimeError(f"binary not found: {binary}")
    selected = tool
    if selected is None:
        if shutil.which("readelf"):
            selected = "readelf"
        elif shutil.which("objdump"):
            selected = "objdump"
        else:
            raise RuntimeError("neither readelf nor objdump is available")
    if selected == "readelf":
        output = _run_tool("readelf", ["--version-info", "--wide"], binary)
    elif selected == "objdump":
        output = _run_tool("objdump", ["-T"], binary)
    else:
        raise RuntimeError(f"unsupported tool: {selected}")
    max_version = max_glibc_version(output)
    versions = glibc_versions(output)
    if max_version is None:
        raise RuntimeError(
            f"{binary}: no GLIBC symbol versions found via {selected} "
            "(expected a dynamically linked Linux ELF)"
        )
    return max_version, versions, selected


def extract_payload_binary(fpk: Path) -> bytes:
    with tarfile.open(fpk, mode="r:gz") as outer:
        member = outer.getmember("app.tgz")
        outer_file = outer.extractfile(member)
        if outer_file is None:
            raise RuntimeError("app.tgz has no data")
        app_bytes = outer_file.read()
    with tarfile.open(fileobj=io.BytesIO(app_bytes), mode="r:gz") as inner:
        member = inner.getmember("guangyapan-rs")
        inner_file = inner.extractfile(member)
        if inner_file is None:
            raise RuntimeError("app.tgz has no guangyapan-rs")
        return inner_file.read()


def verify_binary(
    binary: Path,
    max_allowed: tuple[int, ...],
    *,
    label: str,
    tool: str | None = None,
) -> tuple[tuple[int, ...], list[tuple[int, ...]], str]:
    max_version, versions, used = inspect_binary(binary, tool=tool)
    assert max_version is not None
    if max_version > max_allowed:
        raise RuntimeError(
            f"{label}: max GLIBC version is {format_version(max_version)}, "
            f"exceeds allowed <= {format_version(max_allowed)} "
            f"(found: {', '.join(format_version(v) for v in versions)})"
        )
    return max_version, versions, used


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--max", default="2.36", help="maximum allowed GLIBC version (default: 2.36)")
    parser.add_argument("--binary", required=True, help="Linux ELF binary to inspect")
    parser.add_argument("--fpk", help="optional FPK whose app.tgz/guangyapan-rs must also pass")
    parser.add_argument("--tool", choices=["readelf", "objdump"], help="force inspection tool")
    args = parser.parse_args(argv)
    max_allowed = parse_version(args.max)
    try:
        binary = Path(args.binary).resolve()
        max_version, versions, tool = verify_binary(
            binary, max_allowed, label=str(binary), tool=args.tool
        )
        print(
            f"PASS: {binary.name} max GLIBC {format_version(max_version)} "
            f"<= {format_version(max_allowed)} via {tool} "
            f"(versions: {', '.join(format_version(v) for v in versions)})"
        )
        if args.fpk:
            fpk = Path(args.fpk).resolve()
            payload = extract_payload_binary(fpk)
            with tempfile.TemporaryDirectory(prefix="gyp_glibc_fpk_") as temp_dir:
                extracted = Path(temp_dir) / "guangyapan-rs"
                extracted.write_bytes(payload)
                extracted.chmod(0o755)
                max_payload, payload_versions, tool2 = verify_binary(
                    extracted,
                    max_allowed,
                    label=f"{fpk.name}:app.tgz/guangyapan-rs",
                    tool=args.tool,
                )
            print(
                f"PASS: {fpk.name}:app.tgz/guangyapan-rs max GLIBC "
                f"{format_version(max_payload)} <= {format_version(max_allowed)} "
                f"via {tool2} "
                f"(versions: {', '.join(format_version(v) for v in payload_versions)})"
            )
    except (RuntimeError, KeyError, OSError, tarfile.TarError) as exc:
        print(f"FAIL: {exc}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
