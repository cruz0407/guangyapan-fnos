"""Minimal raw gzip + USTAR reader/writer used only by the B12 audit.

No use of ``tarfile`` for parsing: headers, checksums, padding, owner fields and
entry order are validated directly from bytes so truncation or header drift is
detected instead of being silently repaired by a library.
"""

from __future__ import annotations

import contextlib
import gzip
import struct
import zlib
from collections.abc import Callable, Iterable
from dataclasses import dataclass, replace


class ArchiveError(Exception):
    """Structural archive error (truncation, bad checksum, bad header...)."""


@dataclass(frozen=True)
class RawTarEntry:
    name: str
    typeflag: str  # "0" file, "5" dir
    mode: int
    uid: int
    gid: int
    uname: str
    gname: str
    mtime: int
    size: int
    data: bytes
    magic: str
    version: str
    prefix: str
    checksum_ok: bool
    offset: int

    @property
    def canonical_name(self) -> str:
        return self.name.rstrip("/") or "/"

    @property
    def kind(self) -> str:
        if self.typeflag == "5":
            return "dir"
        if self.typeflag in ("0", "\0"):
            return "file"
        return f"other:{self.typeflag!r}"


@dataclass(frozen=True)
class TarMeta:
    total_bytes: int
    zero_blocks: int
    entry_count: int
    padding_nonzero: bool


@dataclass(frozen=True)
class GzipHeader:
    magic_ok: bool
    method: int
    flags: int
    mtime: int
    xfl: int
    os_byte: int
    compressed_size: int


@dataclass
class Package:
    gzip_header: GzipHeader
    outer: list[RawTarEntry]
    tar_meta: TarMeta
    manifest: bytes
    app_tgz_bytes: bytes
    app: list[RawTarEntry] | None
    app_tar_meta: TarMeta | None
    app_gzip_header: GzipHeader | None

    def outer_map(self) -> dict[str, RawTarEntry]:
        return {e.canonical_name: e for e in self.outer}

    def app_map(self) -> dict[str, RawTarEntry]:
        return {e.canonical_name: e for e in (self.app or [])}


def _decode_raw(value: bytes) -> str:
    return value.split(b"\0", 1)[0].decode("utf-8", errors="replace")


def _parse_octal(field: bytes, label: str, offset: int) -> int:
    text = field.split(b"\0", 1)[0].strip()
    if not text:
        return 0
    try:
        return int(text, 8)
    except ValueError as exc:
        raise ArchiveError(
            f"invalid octal field {label} at offset {offset}: {field!r}"
        ) from exc


def _is_zero_block(block: bytes) -> bool:
    return all(byte == 0 for byte in block)


def _parse_pax(data: bytes, offset: int) -> dict[str, str]:
    records: dict[str, str] = {}
    pos = 0
    while pos < len(data):
        space = data.find(b" ", pos)
        if space < 0:
            raise ArchiveError(f"malformed pax record at offset {offset}")
        try:
            length = int(data[pos:space].decode("ascii"))
        except ValueError as exc:
            raise ArchiveError(f"malformed pax length at offset {offset}") from exc
        record = data[space + 1 : pos + length]
        if len(record) != pos + length - space - 1:
            raise ArchiveError(f"truncated pax record at offset {offset}")
        if b"=" in record:
            key, value = record.split(b"=", 1)
            records[key.decode("utf-8", "replace")] = value.decode(
                "utf-8", "replace"
            ).rstrip("\n")
        pos += length
    return records


def parse_tar(raw: bytes) -> tuple[list[RawTarEntry], TarMeta]:
    entries: list[RawTarEntry] = []
    meta_zero_blocks = 0
    padding_nonzero = False
    offset = 0
    pax_overrides: dict[str, str] = {}
    seen: set[str] = set()
    total = len(raw)

    while True:
        if offset == total:
            raise ArchiveError("tar stream ended without end-of-archive zero blocks")
        if offset + 512 > total:
            raise ArchiveError(
                f"truncated tar header: {total - offset} bytes left at offset {offset}"
            )
        block = raw[offset : offset + 512]
        if _is_zero_block(block):
            # First zero block: require the remaining stream to be all zero and
            # at least 1024 bytes (two classic EOF blocks).
            zeros = 0
            cursor = offset
            while cursor + 512 <= total and _is_zero_block(raw[cursor : cursor + 512]):
                zeros += 1
                cursor += 512
            if cursor != total:
                if cursor + 512 > total and not _is_zero_block(raw[cursor:].ljust(512, b"\0")):
                    raise ArchiveError("garbage bytes after zero blocks")
                if raw[cursor:].strip(b"\0"):
                    raise ArchiveError(
                        f"non-zero bytes after end-of-archive at offset {cursor}"
                    )
            meta_zero_blocks = zeros
            if zeros * 512 < 1024:
                raise ArchiveError(
                    f"tar end-of-archive is truncated: only {zeros} zero block(s)"
                )
            break

        stored_checksum = _parse_octal(block[148:156], "chksum", offset)
        sum_block = block[:148] + b" " * 8 + block[156:]
        computed = sum(sum_block) & 0xFFFFFFFF
        checksum_ok = stored_checksum == computed
        if not checksum_ok:
            raise ArchiveError(
                f"tar header checksum mismatch at offset {offset}: "
                f"stored {stored_checksum}, computed {computed}"
            )

        magic = _decode_raw(block[257:265])
        if not magic.startswith("ustar"):
            raise ArchiveError(
                f"unexpected tar magic {magic!r} at offset {offset} (expected USTAR)"
            )
        version = _decode_raw(block[263:265])
        name_field = _decode_raw(block[0:100])
        prefix_field = _decode_raw(block[345:500])
        name = f"{prefix_field}/{name_field}" if prefix_field else name_field
        mode = _parse_octal(block[100:108], "mode", offset)
        uid = _parse_octal(block[108:116], "uid", offset)
        gid = _parse_octal(block[116:124], "gid", offset)
        size = _parse_octal(block[124:136], "size", offset)
        mtime = _parse_octal(block[136:148], "mtime", offset)
        typeflag = chr(block[156]) if block[156] != 0 else "0"
        uname = _decode_raw(block[265:297])
        gname = _decode_raw(block[297:329])

        data_start = offset + 512
        if typeflag in ("x", "g", "L", "K"):
            if data_start + size > total:
                raise ArchiveError(
                    f"truncated extended header at offset {offset}"
                )
            payload = raw[data_start : data_start + size]
            pad = (512 - (size % 512)) % 512
            if data_start + size + pad > total:
                raise ArchiveError(f"truncated extended header padding at {offset}")
            if typeflag == "x":
                pax_overrides.update(_parse_pax(payload, offset))
            offset = data_start + size + pad
            continue

        size_override = pax_overrides.pop("size", None)
        if size_override is not None:
            with contextlib.suppress(ValueError):
                size = int(size_override)
        path_override = pax_overrides.pop("path", None)
        if path_override:
            name = path_override
        pax_overrides.clear()

        if name == "":
            raise ArchiveError(f"empty tar entry name at offset {offset}")
        if name.startswith("/") or ".." in name.split("/"):
            raise ArchiveError(f"unsafe tar entry name {name!r} at offset {offset}")
        canonical = name.rstrip("/")
        if canonical in seen:
            raise ArchiveError(f"duplicate tar entry: {canonical}")
        seen.add(canonical)

        if typeflag == "5":
            data = b""
            if size != 0:
                raise ArchiveError(
                    f"directory entry {name} claims non-zero size {size}"
                )
            offset = data_start
        elif typeflag in ("0", "\0"):
            if data_start + size > total:
                raise ArchiveError(
                    f"truncated file data for {name}: need {size} bytes, "
                    f"{total - data_start} left"
                )
            data = raw[data_start : data_start + size]
            pad = (512 - (size % 512)) % 512
            if data_start + size + pad > total:
                raise ArchiveError(f"truncated padding for {name}")
            pad_bytes = raw[data_start + size : data_start + size + pad]
            if pad_bytes.strip(b"\0"):
                padding_nonzero = True
            offset = data_start + size + pad
        else:
            raise ArchiveError(f"unsupported tar typeflag {typeflag!r} for {name}")
        entries.append(
            RawTarEntry(
                name=name,
                typeflag=typeflag,
                mode=mode,
                uid=uid,
                gid=gid,
                uname=uname,
                gname=gname,
                mtime=mtime,
                size=size,
                data=data,
                magic=magic,
                version=version,
                prefix=prefix_field,
                checksum_ok=checksum_ok,
                offset=data_start - 512,
            )
        )

    if padding_nonzero:
        raise ArchiveError("non-zero byte found inside tar data padding")
    meta = TarMeta(
        total_bytes=total,
        zero_blocks=meta_zero_blocks,
        entry_count=len(entries),
        padding_nonzero=padding_nonzero,
    )
    return entries, meta


def parse_gzip_header(data: bytes) -> GzipHeader:
    if len(data) < 18:
        raise ArchiveError(f"gzip stream too short: {len(data)} bytes")
    if data[0:2] != b"\x1f\x8b":
        raise ArchiveError("bad gzip magic")
    if data[2] != 8:
        raise ArchiveError(f"unsupported gzip compression method {data[2]}")
    flags = data[3]
    mtime = struct.unpack("<I", data[4:8])[0]
    xfl = data[8]
    os_byte = data[9]
    return GzipHeader(
        magic_ok=True,
        method=data[2],
        flags=flags,
        mtime=mtime,
        xfl=xfl,
        os_byte=os_byte,
        compressed_size=len(data),
    )


def gunzip_strict(data: bytes) -> tuple[bytes, GzipHeader]:
    header = parse_gzip_header(data)
    try:
        raw = gzip.decompress(data)
    except (EOFError, OSError, zlib.error) as exc:
        raise ArchiveError(f"gzip decompression failed: {exc}") from exc
    # Verify that the trailing CRC/size belong to the payload (gzip.decompress
    # already checks them, but make truncation explicit for clarity).
    if len(raw) == 0 and not data:
        raise ArchiveError("empty gzip stream")
    return raw, header


def parse_package(data: bytes) -> Package:
    outer_raw, outer_meta = gunzip_strict(data)
    outer, tar_meta = parse_tar(outer_raw)
    outer_map: dict[str, RawTarEntry] = {}
    for entry in outer:
        outer_map[entry.canonical_name] = entry
    manifest = outer_map["manifest"].data if "manifest" in outer_map else b""
    app_tgz_bytes = (
        outer_map["app.tgz"].data if "app.tgz" in outer_map else b""
    )
    app: list[RawTarEntry] | None = None
    app_meta: TarMeta | None = None
    app_header: GzipHeader | None = None
    if app_tgz_bytes:
        app_raw, app_header = gunzip_strict(app_tgz_bytes)
        app, app_meta = parse_tar(app_raw)
    return Package(
        gzip_header=outer_meta_header(data),
        outer=outer,
        tar_meta=tar_meta,
        manifest=manifest,
        app_tgz_bytes=app_tgz_bytes,
        app=app,
        app_tar_meta=app_meta,
        app_gzip_header=app_header,
    )


def outer_meta_header(data: bytes) -> GzipHeader:
    return parse_gzip_header(data)


def _octal_field(value: int, width: int) -> bytes:
    # width includes trailing NUL
    digits = width - 1
    text = format(value, f"0{digits}o")
    if len(text) > digits:
        raise ArchiveError(f"value {value} does not fit in {digits} octal digits")
    return text.encode("ascii") + b"\0"


def _split_name(name: str) -> tuple[str, str]:
    encoded = name.encode("utf-8")
    if len(encoded) <= 100:
        return name, ""
    for pos in range(len(encoded) - 1, 0, -1):
        if encoded[pos : pos + 1] == b"/" and pos <= 155:
            rest = encoded[pos + 1 :]
            if 0 < len(rest) <= 100:
                return rest.decode("utf-8"), encoded[:pos].decode("utf-8")
    raise ArchiveError(f"cannot encode tar name {name!r}")


def _header(entry: RawTarEntry) -> bytes:
    name = entry.name if entry.typeflag == "5" else entry.name
    if entry.typeflag == "5" and not name.endswith("/"):
        name += "/"
    name_field, prefix_field = _split_name(name)
    block = bytearray(512)
    block[0 : len(name_field)] = name_field.encode("utf-8")
    block[100:108] = _octal_field(entry.mode & 0o7777, 8)
    block[108:116] = _octal_field(entry.uid, 8)
    block[116:124] = _octal_field(entry.gid, 8)
    block[124:136] = _octal_field(entry.size, 12)
    block[136:148] = _octal_field(entry.mtime, 12)
    block[148:156] = b" " * 8
    block[156] = ord("5") if entry.typeflag == "5" else ord("0")
    block[257:263] = b"ustar\0"
    block[263:265] = b"00"
    block[265 : 265 + len(entry.uname)] = entry.uname.encode("utf-8")
    block[297 : 297 + len(entry.gname)] = entry.gname.encode("utf-8")
    block[329:337] = b"0000000\0"
    block[337:345] = b"0000000\0"
    block[345 : 345 + len(prefix_field)] = prefix_field.encode("utf-8")
    checksum = sum(block)
    block[148:156] = format(checksum, "06o").encode("ascii") + b"\0 "
    return bytes(block)


def serialize_tar(
    entries: Iterable[RawTarEntry], *, include_end_blocks: bool = True
) -> bytes:
    out = bytearray()
    for entry in entries:
        data = b"" if entry.typeflag == "5" else entry.data
        normalized = replace(entry, size=len(data), checksum_ok=True)
        out.extend(_header(normalized))
        if entry.typeflag != "5":
            out.extend(data)
            pad = (512 - (len(data) % 512)) % 512
            out.extend(b"\0" * pad)
    if include_end_blocks:
        out.extend(b"\0" * 1024)
    return bytes(out)


def serialize_gzip(raw: bytes) -> bytes:
    return gzip.compress(raw, compresslevel=6, mtime=0)


def validate_gzip_header_stored(header: GzipHeader) -> list[str]:
    errors: list[str] = []
    if not header.magic_ok:
        errors.append("gzip magic invalid")
    if header.method != 8:
        errors.append(f"gzip method {header.method} != 8")
    if header.mtime != 0:
        errors.append(f"gzip mtime not normalised to 0: {header.mtime}")
    return errors


def rewrite_package(
    data: bytes,
    *,
    outer_mutator: Callable[[list[RawTarEntry]], list[RawTarEntry]] | None = None,
    app_mutator: Callable[[list[RawTarEntry]], list[RawTarEntry]] | None = None,
) -> bytes:
    """Parse ``data``, apply entry-list mutations, and re-emit a package."""
    pkg = parse_package(data)
    outer = list(pkg.outer)
    app = list(pkg.app or [])
    if app_mutator is not None:
        app = app_mutator(app)
        new_app_tgz = serialize_gzip(serialize_tar(app))
        outer = [
            replace(e, data=new_app_tgz, size=len(new_app_tgz))
            if e.canonical_name == "app.tgz"
            else e
            for e in outer
        ]
    if outer_mutator is not None:
        outer = outer_mutator(outer)
    return serialize_gzip(serialize_tar(outer))
