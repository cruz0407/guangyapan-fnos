"""Normalisation, comparison and archive-rewrite helpers for packaging parity.

Parity contract compared here (captured from legacy ``build_fpk.py`` output):
entry set, entry type, permission bits, uid/gid/uname/gname, file size and
content SHA-256, plus the generated ``manifest`` bytes/fields.

Intentionally *not* compared: tar flavour (USTAR vs PAX), tar mtimes, gzip
headers/compression level, and raw bytes of the nested ``app.tgz`` (compared
recursively as entries instead).
"""

from __future__ import annotations

import hashlib
import io
import tarfile
from dataclasses import dataclass
from pathlib import Path


@dataclass(frozen=True)
class Entry:
    name: str
    kind: str  # "file" | "dir" | "other"
    mode: int
    uid: int
    gid: int
    uname: str
    gname: str
    size: int
    sha256: str | None


@dataclass(frozen=True)
class RawEntry:
    name: str
    kind: str
    mode: int
    uid: int
    gid: int
    uname: str
    gname: str
    data: bytes


@dataclass
class FpkView:
    outer: dict[str, Entry]
    outer_blobs: dict[str, bytes]
    app: dict[str, Entry] | None
    app_blobs: dict[str, bytes] | None
    manifest: bytes
    app_tgz_bytes: bytes


def _collect(tar: tarfile.TarFile) -> tuple[dict[str, Entry], dict[str, bytes]]:
    entries: dict[str, Entry] = {}
    blobs: dict[str, bytes] = {}
    for member in tar.getmembers():
        name = member.name.rstrip("/")
        if member.isdir():
            kind = "dir"
        elif member.isfile():
            kind = "file"
        else:
            kind = "other"
        if kind == "file":
            handle = tar.extractfile(member)
            data = handle.read() if handle is not None else b""
        else:
            data = b""
        entries[name] = Entry(
            name=name,
            kind=kind,
            mode=member.mode & 0o7777,
            uid=member.uid,
            gid=member.gid,
            uname=member.uname,
            gname=member.gname,
            size=member.size,
            sha256=hashlib.sha256(data).hexdigest() if kind == "file" else None,
        )
        blobs[name] = data
    return entries, blobs


def read_tgz_bytes(data: bytes) -> tuple[dict[str, Entry], dict[str, bytes]]:
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:gz") as tar:
        return _collect(tar)


def read_tgz_file(path: str | Path) -> tuple[dict[str, Entry], dict[str, bytes]]:
    with tarfile.open(path, mode="r:gz") as tar:
        return _collect(tar)


def read_fpk(path: str | Path) -> FpkView:
    with tarfile.open(path, mode="r:gz") as tar:
        outer, outer_blobs = _collect(tar)
    manifest = outer_blobs.get("manifest", b"")
    app_tgz_bytes = outer_blobs.get("app.tgz", b"")
    app: dict[str, Entry] | None = None
    app_blobs: dict[str, bytes] | None = None
    if app_tgz_bytes:
        app, app_blobs = read_tgz_bytes(app_tgz_bytes)
    return FpkView(
        outer=outer,
        outer_blobs=outer_blobs,
        app=app,
        app_blobs=app_blobs,
        manifest=manifest,
        app_tgz_bytes=app_tgz_bytes,
    )


def diff_entries(expected: dict[str, Entry], actual: dict[str, Entry]) -> list[str]:
    diffs: list[str] = []
    for name in sorted(expected.keys() - actual.keys()):
        diffs.append(f"missing entry: {name}")
    for name in sorted(actual.keys() - expected.keys()):
        diffs.append(f"unexpected entry: {name}")
    for name in sorted(expected.keys() & actual.keys()):
        exp, act = expected[name], actual[name]
        if exp.kind != act.kind:
            diffs.append(
                f"type mismatch for {name}: expected {exp.kind}, got {act.kind}"
            )
            continue
        if exp.mode != act.mode:
            diffs.append(
                f"mode mismatch for {name}: expected {oct(exp.mode)}, got {oct(act.mode)}"
            )
        if (exp.uid, exp.gid, exp.uname, exp.gname) != (
            act.uid,
            act.gid,
            act.uname,
            act.gname,
        ):
            diffs.append(
                "owner mismatch for "
                f"{name}: expected {exp.uid}:{exp.gid} {exp.uname}:{exp.gname}, "
                f"got {act.uid}:{act.gid} {act.uname}:{act.gname}"
            )
        if exp.size != act.size:
            diffs.append(
                f"size mismatch for {name}: expected {exp.size}, got {act.size}"
            )
        if exp.kind == "file" and exp.sha256 != act.sha256:
            diffs.append(
                f"content mismatch for {name}: expected sha256 {exp.sha256}, got {act.sha256}"
            )
    return diffs


def parse_manifest_fields(manifest: bytes) -> dict[str, str]:
    text = manifest.decode("utf-8")
    fields: dict[str, str] = {}
    for line in text.splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
            value = value[1:-1]
        fields[key.strip()] = value
    return fields


def diff_manifest(expected: bytes, actual: bytes) -> list[str]:
    diffs: list[str] = []
    if b"\r" in actual:
        diffs.append("manifest: contains CR bytes (must be LF-only)")
    if not actual.endswith(b"\n"):
        diffs.append("manifest: missing trailing newline")
    exp_fields = parse_manifest_fields(expected)
    act_fields = parse_manifest_fields(actual)
    for key in exp_fields:
        if key not in act_fields:
            diffs.append(f"manifest: missing field: {key}")
        elif exp_fields[key] != act_fields[key]:
            diffs.append(
                f"manifest: value mismatch for {key}: expected {exp_fields[key]!r}, got {act_fields[key]!r}"
            )
    for key in act_fields:
        if key not in exp_fields:
            diffs.append(f"manifest: unexpected field: {key}")
    if not diffs:
        if list(exp_fields.keys()) != list(act_fields.keys()):
            diffs.append("manifest: field order mismatch")
        elif expected != actual:
            diffs.append("manifest: raw bytes differ")
    return diffs


def diff_fpk(expected: FpkView, actual: FpkView) -> list[str]:
    diffs: list[str] = []

    exp_outer = {k: v for k, v in expected.outer.items() if k != "app.tgz"}
    act_outer = {k: v for k, v in actual.outer.items() if k != "app.tgz"}
    diffs.extend(diff_entries(exp_outer, act_outer))

    if ("app.tgz" in expected.outer) != ("app.tgz" in actual.outer):
        diffs.append("outer app.tgz presence mismatch")
    elif "app.tgz" in expected.outer and "app.tgz" in actual.outer:
        exp_meta = expected.outer["app.tgz"]
        act_meta = actual.outer["app.tgz"]
        if exp_meta.kind != act_meta.kind:
            diffs.append(f"outer app.tgz type mismatch: {exp_meta.kind} != {act_meta.kind}")
        if exp_meta.mode != act_meta.mode:
            diffs.append(
                f"outer app.tgz mode mismatch: expected {oct(exp_meta.mode)}, got {oct(act_meta.mode)}"
            )
        if (exp_meta.uid, exp_meta.gid, exp_meta.uname, exp_meta.gname) != (
            act_meta.uid,
            act_meta.gid,
            act_meta.uname,
            act_meta.gname,
        ):
            diffs.append("outer app.tgz owner mismatch")

    if expected.app is None or actual.app is None:
        if (expected.app is None) != (actual.app is None):
            diffs.append("app.tgz entries presence mismatch")
    else:
        diffs.extend(f"app.tgz: {item}" for item in diff_entries(expected.app, actual.app))

    diffs.extend(diff_manifest(expected.manifest, actual.manifest))
    return diffs


def to_raw(view: FpkView) -> dict[str, RawEntry]:
    raw: dict[str, RawEntry] = {}
    for name, entry in view.outer.items():
        raw[name] = RawEntry(
            name=name,
            kind=entry.kind,
            mode=entry.mode,
            uid=entry.uid,
            gid=entry.gid,
            uname=entry.uname,
            gname=entry.gname,
            data=view.outer_blobs.get(name, b""),
        )
    return raw


def write_tgz(raw_entries: dict[str, RawEntry]) -> bytes:
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz", format=tarfile.PAX_FORMAT) as tar:
        for name in sorted(raw_entries):
            entry = raw_entries[name]
            arcname = entry.name + ("/" if entry.kind == "dir" else "")
            info = tarfile.TarInfo(name=arcname)
            info.mode = entry.mode
            info.uid = entry.uid
            info.gid = entry.gid
            info.uname = entry.uname
            info.gname = entry.gname
            if entry.kind == "dir":
                info.type = tarfile.DIRTYPE
                info.size = 0
                tar.addfile(info)
            else:
                info.type = tarfile.REGTYPE
                info.size = len(entry.data)
                tar.addfile(info, io.BytesIO(entry.data))
    return buffer.getvalue()


def write_fpk(outer: dict[str, RawEntry]) -> bytes:
    return write_tgz(outer)
