"""Independent packaging audit (B12).

This package deliberately does NOT import ``tests.packaging_parity``. It
contains its own raw gzip/USTAR reader, contract verifier and fault-injection
controls so the P1 packager is checked independently of its original tests.
"""
