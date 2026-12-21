"""Independent specification of the legacy hash rules (a422a06 hash_utils.py).

Written from the documented behavior only; it does NOT import
``guangyapan.hash_utils``.  Every expected vector in ``vectors.json`` is
produced through this module and cross-checked against the legacy build by
``generate_vectors.py --verify-legacy`` and by the tests.

Recorded rules
--------------

MD5
    Plain MD5 of the whole file, lowercase 32-char hex.

GCID
    ``block_size`` depends on the file size:

    ===========================  =========
    file size                    block size
    ===========================  =========
    ``<= 0x8000000`` (128 MiB)   262144 (256 KiB)
    ``<= 0x10000000`` (256 MiB)  524288 (512 KiB)
    ``<= 0x20000000`` (512 MiB)  1048576 (1 MiB)
    larger                       2097152 (2 MiB)
    ===========================  =========

    The file is read sequentially in ``block_size`` chunks (the last chunk may
    be shorter, empty file yields no chunk).  Each chunk is hashed with raw
    SHA1 (20-byte digest); those digests are concatenated and hashed again
    with SHA1.  The result is uppercase hex (empty file → SHA1(empty)).

CID
    ``file_size < 61440`` (60 KiB): CID = SHA1(whole file), uppercase hex
    (empty file → SHA1(empty)).  Otherwise with ``mid = file_size // 3`` and
    segment length ``20480`` (20 KiB), the three segments
    ``[0, 20480)``, ``[mid, mid + 20480)``, ``[file_size - 20480, file_size)``
    are concatenated in that order and hashed with SHA1, uppercase hex.
    (For size >= 61440 the three ranges never overlap; the legacy chunked
    single pass visits them in the same ascending order.)

Returned mapping
    ``calculate_all_hashes`` → ``{"md5", "gcid", "cid", "fileSize"}``;
    ``calculate_gcid_cid`` → ``{"gcid", "cid", "fileSize"}``;
    ``calculate_file_md5`` → lowercase md5 string.
"""

# ruff: noqa: S104, S110, SIM105, SIM117, BLE001, UP031, S324
# The MD5/SHA1 primitives are the legacy protocol contract, not a security choice.

import hashlib

GCID_BLOCK_TIERS = (
    (0x8000000, 262144),    # <= 128 MiB -> 256 KiB
    (0x10000000, 524288),   # <= 256 MiB -> 512 KiB
    (0x20000000, 1048576),  # <= 512 MiB -> 1 MiB
)
GCID_BLOCK_LARGE = 2097152  # 2 MiB

CID_MIN_SIZE = 61440
CID_SEGMENT = 20480

EMPTY_SHA1_UPPER = "DA39A3EE5E6B4B0D3255BFEF95601890AFD80709"
EMPTY_MD5 = "d41d8cd98f00b204e9800998ecf8427e"


def gcid_block_size(file_size: int) -> int:
    for limit, block in GCID_BLOCK_TIERS:
        if file_size <= limit:
            return block
    return GCID_BLOCK_LARGE


def cid_ranges(file_size: int):
    if file_size < CID_MIN_SIZE:
        return [(0, file_size)]
    mid = file_size // 3
    return [
        (0, CID_SEGMENT),
        (mid, mid + CID_SEGMENT),
        (file_size - CID_SEGMENT, file_size),
    ]


def reference_hashes(file_path: str) -> dict:
    """Compute md5/gcid/cid from the rules above, streaming the file once."""
    import os

    file_size = os.path.getsize(file_path)
    block = gcid_block_size(file_size)
    ranges = cid_ranges(file_size)

    md5 = hashlib.md5()  # pi-lens-ignore: python-weak-hash -- legacy protocol MD5 rule under test
    gcid_outer = hashlib.sha1()  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test
    cid_hasher = hashlib.sha1()  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test

    with open(file_path, "rb") as f:
        offset = 0
        while offset < file_size:
            want = min(block, file_size - offset)
            buf = bytearray()
            while len(buf) < want:
                part = f.read(want - len(buf))
                if not part:
                    break
                buf.extend(part)
            chunk = bytes(buf)
            if not chunk:
                break
            md5.update(chunk)
            gcid_outer.update(hashlib.sha1(chunk).digest())  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test
            chunk_end = offset + len(chunk)
            for r_start, r_end in ranges:
                lo = max(offset, r_start)
                hi = min(chunk_end, r_end)
                if lo < hi:
                    cid_hasher.update(chunk[lo - offset:hi - offset])
            offset = chunk_end

    return {
        "md5": md5.hexdigest(),
        "gcid": gcid_outer.hexdigest().upper(),
        "cid": cid_hasher.hexdigest().upper(),
        "fileSize": file_size,
    }


def reference_hashes_declared(file_path: str, declared_size: int) -> dict:
    """Reference hashes for a declared size whose stream may shrink or grow.

    Rules (mirroring legacy ``getsize`` then ``open`` + ``_read_exact``):
    block size and CID ranges come from ``declared_size``; reads never exceed
    the declared remaining bytes (extra bytes on disk are ignored); if EOF is
    reached early the partial chunk read so far is hashed and the loop stops.
    """
    block = gcid_block_size(declared_size)
    ranges = cid_ranges(declared_size)
    md5 = hashlib.md5()  # pi-lens-ignore: python-weak-hash -- legacy protocol MD5 rule under test
    gcid_outer = hashlib.sha1()  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test
    cid_hasher = hashlib.sha1()  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test

    with open(file_path, "rb") as f:
        offset = 0
        while offset < declared_size:
            want = min(block, declared_size - offset)
            buf = bytearray()
            while len(buf) < want:
                part = f.read(want - len(buf))
                if not part:
                    break
                buf.extend(part)
            chunk = bytes(buf)
            if not chunk:
                break
            md5.update(chunk)
            gcid_outer.update(hashlib.sha1(chunk).digest())  # pi-lens-ignore: python-weak-hash -- legacy protocol SHA1 rule under test
            chunk_end = offset + len(chunk)
            for r_start, r_end in ranges:
                lo = max(offset, r_start)
                hi = min(chunk_end, r_end)
                if lo < hi:
                    cid_hasher.update(chunk[lo - offset:hi - offset])
            offset = chunk_end

    return {
        "md5": md5.hexdigest(),
        "gcid": gcid_outer.hexdigest().upper(),
        "cid": cid_hasher.hexdigest().upper(),
        "fileSize": declared_size,
    }


def reference_file_md5(file_path: str) -> str:
    hasher = hashlib.md5()  # pi-lens-ignore: python-weak-hash -- legacy protocol MD5 rule under test
    with open(file_path, "rb") as f:
        while True:
            chunk = f.read(1048576)
            if not chunk:
                break
            hasher.update(chunk)
    return hasher.hexdigest()
