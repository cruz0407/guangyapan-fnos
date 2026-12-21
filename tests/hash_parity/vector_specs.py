"""Frozen vector denominator for the hash-kernel parity judge (B7).

Sizes cover: empty file, tiny files, CID 60 KiB threshold boundaries, GCID
256 KiB block boundaries, multi-block segment offsets, a >16 MiB streaming
file, and the GCID 128/256/512 MiB tier boundaries (zero-filled files created
by truncate() so no large payloads are stored in the repository).
"""

# ruff: noqa: S104, S110, UP031

MIB = 1024 * 1024

VECTOR_SPECS = [
    {"id": "V01", "kind": "pattern", "size": 0, "seed": "v01", "note": "empty file"},
    {"id": "V02", "kind": "pattern", "size": 1, "seed": "v02", "note": "single byte"},
    {"id": "V03", "kind": "pattern", "size": 100, "seed": "v03", "note": "tiny file"},
    {"id": "V04", "kind": "pattern", "size": 20480, "seed": "v04", "note": "one CID segment (20 KiB)"},
    {"id": "V05", "kind": "pattern", "size": 40960, "seed": "v05", "note": "two CID segments (40 KiB)"},
    {"id": "V06", "kind": "pattern", "size": 61439, "seed": "v06", "note": "CID single-range just below 61440"},
    {"id": "V07", "kind": "pattern", "size": 61440, "seed": "v07", "note": "CID three-range at exactly 61440"},
    {"id": "V08", "kind": "pattern", "size": 61441, "seed": "v08", "note": "CID three-range, 1-byte gap at 40960"},
    {"id": "V09", "kind": "pattern", "size": 100000, "seed": "v09", "note": "CID segments inside first 256 KiB block"},
    {"id": "V10", "kind": "pattern", "size": 262143, "seed": "v10", "note": "GCID just below 256 KiB block"},
    {"id": "V11", "kind": "pattern", "size": 262144, "seed": "v11", "note": "GCID exactly one 256 KiB block"},
    {"id": "V12", "kind": "pattern", "size": 262145, "seed": "v12", "note": "GCID 256 KiB + 1 byte"},
    {"id": "V13", "kind": "pattern", "size": 300000, "seed": "v13", "note": "CID head/mid in block 0, tail in block 1"},
    {"id": "V14", "kind": "pattern", "size": 524288, "seed": "v14", "note": "GCID exactly two 256 KiB blocks"},
    {"id": "V15", "kind": "pattern", "size": 524289, "seed": "v15", "note": "GCID two blocks + 1 byte"},
    {"id": "V16", "kind": "pattern", "size": 750000, "seed": "v16", "note": "CID mid range crosses block boundary 262144"},
    {"id": "V17", "kind": "pattern", "size": 1000000, "seed": "v17", "note": "multi-block with non-aligned tail"},
    {"id": "V18", "kind": "pattern", "size": MIB + 7, "seed": "v18", "note": "1 MiB + 7 bytes"},
    {"id": "V19", "kind": "pattern", "size": 5 * MIB + 123, "seed": "v19", "note": "5 MiB + 123 (21 blocks)"},
    {"id": "V20", "kind": "pattern", "size": 16 * MIB + 1, "seed": "v20", "note": "streaming >16 MiB progress window"},
    {"id": "Z01", "kind": "zeros", "size": 0x8000000, "note": "GCID tier limit 128 MiB -> 256 KiB blocks"},
    {"id": "Z02", "kind": "zeros", "size": 0x8000001, "note": "GCID crosses into 512 KiB blocks"},
    {"id": "Z03", "kind": "zeros", "size": 0x10000000, "note": "GCID tier limit 256 MiB -> 512 KiB blocks"},
    {"id": "Z04", "kind": "zeros", "size": 0x10000001, "note": "GCID crosses into 1 MiB blocks"},
    {"id": "Z05", "kind": "zeros", "size": 0x20000000, "note": "GCID tier limit 512 MiB -> 1 MiB blocks"},
    {"id": "Z06", "kind": "zeros", "size": 0x20000001, "note": "GCID crosses into 2 MiB blocks"},
]

VECTOR_BY_ID = {spec["id"]: spec for spec in VECTOR_SPECS}

