"""Isolated harness for the OSS physical-upload parity judge.

Scope: ``tests/oss_parity/`` only.  Every test uses:

* an isolated temporary directory with synthetic files;
* a loopback HTTP fake cloud API (``get_res_center_token``,
  ``check_can_flash_upload``, ``get_info_by_task_id`` only -- cloud login and
  STS request assertions are out of scope, owned by the cloud/CLI judge);
* a loopback HTTP minimal OSS endpoint plus an injected fake ``oss2`` SDK
  module (``FakeOss2Controller``) so the legacy upload chain really transfers
  bytes over loopback without installing or touching the real Aliyun SDK;
* fake credentials only, never real recordings;
* ``NetworkGuard`` blocking every non-loopback ``connect()``;
* a fake ``time`` module on the client module so 1s polling sleeps are
  deterministic and instant.

The module under test can be redirected to a disposable copy with
``OSS_PARITY_MODULE_ROOT`` (used by the negative-control runner).
"""

# ruff: noqa: A002, B010, C416, S104, S105, S106, S108, S110, S310, S314, S324, S603, SIM105, SIM117, BLE001, UP031
# pyright: reportAttributeAccessIssue=false, reportOptionalCall=false, reportIncompatibleMethodOverride=false, reportOptionalSubscript=false, reportArgumentType=false, reportOptionalMemberAccess=false, reportGeneralTypeIssues=false, reportUnknownMemberType=false, reportUnknownVariableType=false, reportUnknownParameterType=false, reportUnknownArgumentType=false, reportMissingParameterType=false, reportIndexIssue=false

import hashlib
import http.server
import json
import os
import shutil
import socket
import sys
import tempfile
import threading
import types
import unittest
import urllib.parse
import urllib.request
import xml.etree.ElementTree as ET
from pathlib import Path
from types import SimpleNamespace
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[2]
IS_POSIX = os.name == "posix"

FAKE_ACCESS_TOKEN = "FAKE-OSS-PARITY-ACCESS-TOKEN"
FAKE_CREDS = {
    "accessKeyID": "AK-OSS-PARITY-FAKE",
    "secretAccessKey": "SK-OSS-PARITY-FAKE-SECRET",
    "sessionToken": "STS-OSS-PARITY-FAKE-TOKEN",
}

ALLOWED_CLOUD_PATHS = {
    "/userres/v2/get_res_center_token",
    "/userres/v1/check_can_flash_upload",
    "/userres/v1/file/get_info_by_task_id",
}


# --------------------------------------------------------------------------- #
# module loader (supports a mutated disposable copy)
# --------------------------------------------------------------------------- #
_MODULE_CACHE = {}


def module_root() -> Path:
    return Path(os.environ.get("OSS_PARITY_MODULE_ROOT") or REPO_ROOT)


def safe_delivery_mode() -> bool:
    """True when the target implements the approved safe-delivery contract.

    Legacy Python runs without this flag and keeps its historical contract
    (including recorded legacy defects).  The Rust target sets
    ``OSS_PARITY_SAFE_DELIVERY=1`` so approved safety differences are asserted
    instead of the old defect behavior.
    """
    return os.environ.get("OSS_PARITY_SAFE_DELIVERY", "").strip().lower() in (
        "1", "true", "yes", "on",
    )


def load_legacy():
    root = str(module_root())
    if root in _MODULE_CACHE:
        return _MODULE_CACHE[root]
    for name in list(sys.modules):
        if name == "guangyapan" or name.startswith("guangyapan."):
            del sys.modules[name]
    sys.path.insert(0, root)
    try:
        import guangyapan.client as client
        import guangyapan.hash_utils as hash_utils
        import guangyapan.ratelimit as ratelimit
    finally:
        try:
            sys.path.remove(root)
        except ValueError:
            pass
    _MODULE_CACHE[root] = SimpleNamespace(
        client=client, hash_utils=hash_utils, ratelimit=ratelimit
    )
    return _MODULE_CACHE[root]


# --------------------------------------------------------------------------- #
# deterministic synthetic payloads
# --------------------------------------------------------------------------- #
def _block_for(seed: str) -> bytes:
    digest = hashlib.sha256(seed.encode("utf-8")).digest()
    return bytes((i * 131 + digest[i % 32]) % 256 for i in range(4096))


def _payload_unit(block: bytes, unit_index: int) -> bytes:
    """Return a deterministic 1 MiB unit that differs per 1 MiB index."""
    shift = (unit_index * 17) % 256
    shifted = bytes((b + shift) % 256 for b in block)
    return shifted * 256


def payload(size: int, seed: str = "oss") -> bytes:
    if size <= 0:
        return b""
    block = _block_for(seed)
    out = bytearray()
    unit_index = 0
    while len(out) < size:
        unit = _payload_unit(block, unit_index)
        n = min(len(unit), size - len(out))
        out.extend(unit[:n])
        unit_index += 1
    return bytes(out)


def write_synthetic_file(path: str, size: int, seed: str = "oss"):
    """Write a deterministic file and return {size, sha256}."""
    os.makedirs(os.path.dirname(os.path.abspath(path)), exist_ok=True)
    block = _block_for(seed)
    sha = hashlib.sha256()
    remaining = int(size)
    unit_index = 0
    with open(path, "wb") as handle:
        while remaining > 0:
            unit = _payload_unit(block, unit_index)
            n = min(len(unit), remaining)
            chunk = unit[:n]
            handle.write(chunk)
            sha.update(chunk)
            remaining -= n
            unit_index += 1
    return {"size": size, "sha256": sha.hexdigest()}


# --------------------------------------------------------------------------- #
# outbound network guard
# --------------------------------------------------------------------------- #
def _is_loopback(host: str) -> bool:
    return (
        host in ("localhost", "::1", "")
        or host.startswith(("127.", "::ffff:127."))
    )


class NetworkGuard:
    """Record and refuse any socket connect() that leaves the loopback range."""

    def __init__(self):
        self.attempted = []
        self._orig = None  # type: ignore[assignment]

    def __enter__(self):
        guard = self
        self._orig = socket.socket.connect

        def guarded(sock, address, *a, **k):
            if isinstance(address, tuple) and address:
                host = str(address[0])
                port = address[1] if len(address) > 1 else None
            else:
                host, port = str(address), -1
            if not _is_loopback(host):
                guard.attempted.append((host, port))
                raise OSError("blocked external network access to %s:%s" % (host, port))
            assert guard._orig is not None
            return guard._orig(sock, address, *a, **k)

        socket.socket.connect = guarded  # type: ignore[method-assign]
        return self

    def __exit__(self, exc_type, exc, tb):
        if self._orig is not None:
            socket.socket.connect = self._orig  # type: ignore[method-assign]
        return False


class FakeTime:
    """Deterministic clock for the client module."""

    def __init__(self, now: float = 1700000000.0):
        self.now = now
        self.sleeps = []

    def time(self):
        return self.now

    def monotonic(self):
        return self.now

    def sleep(self, seconds):
        self.sleeps.append(seconds)


# --------------------------------------------------------------------------- #
# loopback fake cloud API (only the three upload-chain endpoints)
# --------------------------------------------------------------------------- #
class LoopbackCloud:
    def __init__(self, oss_url: str):
        self.oss_url = oss_url
        self.requests = []
        self.unexpected = []
        self._lock = threading.Lock()
        self.token_response = {
            "code": 0,
            "data": {
                "taskId": "task-1",
                "provider": 1,
                "creds": dict(FAKE_CREDS),
                "bucketName": "test-bucket",
                "endPoint": "oss.example.invalid",
                "fullEndPoint": oss_url,
                "objectPath": "objects/obj-1.bin",
            },
        }
        self.flash_response = {"code": 0, "data": {"canFlashUpload": False}}
        self.flash_handler = None
        self.token_handler = None
        self.poll_responses = []
        self.poll_handler = None
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _CloudHandler)
        self._server.cloud = self
        self._thread = threading.Thread(
            target=lambda: self._server.serve_forever(poll_interval=0.01), daemon=True
        )
        self._thread.start()

    @property
    def url(self):
        host, port = self._server.server_address[:2]
        return f"http://{host}:{port}"

    def stop(self):
        try:
            self._server.shutdown()
            self._server.server_close()
        except Exception:
            pass

    def handle(self, method, path, headers, body):
        with self._lock:
            self.requests.append(
                {
                    "method": method,
                    "path": path,
                    "headers": {str(k).lower(): v for k, v in headers.items()},
                    "body": body,
                }
            )
        if path == "/userres/v2/get_res_center_token":
            if self.token_handler is not None:
                return self.token_handler(body, len(self.requests))
            return 200, self.token_response
        if path == "/userres/v1/check_can_flash_upload":
            if self.flash_handler is not None:
                return self.flash_handler(body, len(self.requests))
            return 200, self.flash_response
        if path == "/userres/v1/file/get_info_by_task_id":
            index = len([r for r in self.requests if r["path"] == path]) - 1
            if self.poll_handler is not None:
                return self.poll_handler(body, index, headers)
            if self.poll_responses:
                item = self.poll_responses.pop(0)
                if callable(item):
                    item = item(body, index)
                return item if isinstance(item, tuple) else (200, item)
            return 200, {"code": 0, "data": {"fileId": "file-1", "fileName": "file.bin"}}
        with self._lock:
            self.unexpected.append({"method": method, "path": path})
        return 404, {"error": "unexpected cloud path", "path": path}

    def paths(self):
        with self._lock:
            return [r["path"] for r in self.requests]

    def calls(self, suffix):
        with self._lock:
            return [r for r in self.requests if r["path"].endswith(suffix)]

    def reset(self):
        with self._lock:
            self.requests.clear()
            self.unexpected.clear()
        self.poll_responses = []


class _CloudHandler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):  # noqa: A002
        return

    def _read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(length) if length > 0 else b""

    def _serve(self, method):
        raw = self._read_body()
        try:
            body = json.loads(raw.decode("utf-8")) if raw else {}
        except Exception:
            body = {"_raw": raw.decode("utf-8", "replace")}
        cloud = self.server.cloud
        status, payload = cloud.handle(
            method, self.path, dict(self.headers.items()), body
        )
        data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", "application/json; charset=utf-8")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        self._serve("POST")

    def do_GET(self):
        self._serve("GET")


# --------------------------------------------------------------------------- #
# loopback minimal OSS endpoint
# --------------------------------------------------------------------------- #
class LoopbackOss:
    """Minimal loopback object/multipart endpoint used by the fake SDK."""

    KEEP_BODY_LIMIT = 8 * 1024 * 1024

    def __init__(self):
        self.requests = []
        self.objects = {}
        self.uploads = {}
        self.aborted_uploads = []
        self.completed_uploads = []
        self._lock = threading.Lock()
        self._seq = 0
        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _OssHandler)
        self._server.oss = self
        self._thread = threading.Thread(
            target=lambda: self._server.serve_forever(poll_interval=0.01), daemon=True
        )
        self._thread.start()

    @property
    def url(self):
        host, port = self._server.server_address[:2]
        return f"http://{host}:{port}"

    def stop(self):
        try:
            self._server.shutdown()
            self._server.server_close()
        except Exception:
            pass

    def next_upload_id(self):
        with self._lock:
            self._seq += 1
            return "upload-%d" % self._seq

    def handle(self, method, raw_path, headers, body):
        split = urllib.parse.urlsplit(raw_path)
        query = urllib.parse.parse_qs(split.query, keep_blank_values=True)
        path = urllib.parse.unquote(split.path).lstrip("/")
        if "/" in path:
            bucket, key = path.split("/", 1)
        else:
            bucket, key = path, ""
        record = {
            "method": method,
            "bucket": bucket,
            "key": key,
            "query": {k: v[0] if len(v) == 1 else v for k, v in query.items()},
            "headers": {str(k).lower(): v for k, v in headers.items()},
            "body_size": len(body),
            "body_sha256": hashlib.sha256(body).hexdigest(),
        }
        with self._lock:
            self.requests.append(record)

        if method == "POST" and "uploads" in query:
            upload_id = self.next_upload_id()
            with self._lock:
                self.uploads[upload_id] = {
                    "bucket": bucket,
                    "key": key,
                    "parts": {},
                    "aborted": False,
                    "completed": False,
                }
            xml = (
                "<InitiateMultipartUploadResult>"
                "<Bucket>%s</Bucket><Key>%s</Key><UploadId>%s</UploadId>"
                "</InitiateMultipartUploadResult>" % (bucket, key, upload_id)
            ).encode("utf-8")
            return 200, {"Content-Type": "application/xml"}, xml

        if method == "PUT" and "uploadId" in query and "partNumber" in query:
            upload_id = query["uploadId"][0]
            part_no = int(query["partNumber"][0])
            with self._lock:
                upload = self.uploads.get(upload_id)
            if upload is None:
                return 404, {"Content-Type": "application/xml"}, b"<Error>NoUpload</Error>"
            etag = hashlib.sha256(body).hexdigest()
            with self._lock:
                upload["parts"][part_no] = {
                    "body": body if len(body) <= self.KEEP_BODY_LIMIT else None,
                    "size": len(body),
                    "sha256": hashlib.sha256(body).hexdigest(),
                    "etag": etag,
                }
            return 200, {"ETag": etag, "Content-Type": "application/xml"}, b""

        if method == "POST" and "uploadId" in query:
            upload_id = query["uploadId"][0]
            with self._lock:
                upload = self.uploads.get(upload_id)
            if upload is None:
                return 404, {"Content-Type": "application/xml"}, b"<Error>NoUpload</Error>"
            parts = {}
            try:
                root = ET.fromstring(body.decode("utf-8") or "<CompleteMultipartUpload/>")
                for node in root.findall("Part"):
                    no = int(node.findtext("PartNumber") or 0)
                    etag = (node.findtext("ETag") or "").strip('"')
                    parts[no] = etag
            except Exception as exc:
                return 400, {"Content-Type": "application/xml"}, (
                    "<Error>BadXml:%s</Error>" % exc
                ).encode("utf-8")
            with self._lock:
                stored_parts = upload["parts"]
                if sorted(parts) != sorted(stored_parts):
                    return 400, {"Content-Type": "application/xml"}, b"<Error>PartListMismatch</Error>"
                ordered = []
                for no in sorted(parts):
                    stored = stored_parts[no]
                    if stored["etag"] != parts[no]:
                        return 400, {"Content-Type": "application/xml"}, b"<Error>EtagMismatch</Error>"
                    ordered.append(stored)
                if any(p["body"] is None for p in ordered):
                    return 500, {"Content-Type": "application/xml"}, b"<Error>BodyMissing</Error>"
                body_bytes = b"".join(p["body"] for p in ordered)
                etag = hashlib.sha256(body_bytes).hexdigest()
                self.objects[(bucket, key)] = {
                    "size": len(body_bytes),
                    "sha256": hashlib.sha256(body_bytes).hexdigest(),
                    "etag": etag,
                    "body": body_bytes if len(body_bytes) <= self.KEEP_BODY_LIMIT else None,
                    "parts": [
                        {
                            "part_number": no,
                            "size": stored_parts[no]["size"],
                            "etag": stored_parts[no]["etag"],
                        }
                        for no in sorted(parts)
                    ],
                }
                upload["completed"] = True
                self.completed_uploads.append(
                    {"upload_id": upload_id, "parts": sorted(parts), "etag": etag}
                )
            xml = (
                "<CompleteMultipartUploadResult><Bucket>%s</Bucket><Key>%s</Key>"
                "<ETag>%s</ETag></CompleteMultipartUploadResult>" % (bucket, key, etag)
            ).encode("utf-8")
            return 200, {"Content-Type": "application/xml"}, xml

        if method == "PUT":
            etag = hashlib.sha256(body).hexdigest()
            with self._lock:
                self.objects[(bucket, key)] = {
                    "size": len(body),
                    "sha256": hashlib.sha256(body).hexdigest(),
                    "etag": etag,
                    "body": body if len(body) <= self.KEEP_BODY_LIMIT else None,
                    "parts": None,
                }
            return 200, {"ETag": etag, "Content-Type": "application/xml"}, b""

        if method == "DELETE" and "uploadId" in query:
            upload_id = query["uploadId"][0]
            with self._lock:
                upload = self.uploads.get(upload_id)
                if upload is not None:
                    upload["aborted"] = True
                    upload["parts"].clear()
                self.aborted_uploads.append(upload_id)
            return 204, {}, b""

        return 404, {"Content-Type": "application/xml"}, b"<Error>Unsupported</Error>"

    def reset(self):
        with self._lock:
            self.requests.clear()
            self.objects.clear()
            self.uploads.clear()
            self.aborted_uploads.clear()
            self.completed_uploads.clear()

    def object_for(self, key):
        for (_bucket, obj_key), value in self.objects.items():
            if obj_key == key:
                return value
        return None


class _OssHandler(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, format, *args):  # noqa: A002
        return

    def _read_body(self):
        length = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(length) if length > 0 else b""

    def _serve(self, method):
        body = self._read_body()
        oss = self.server.oss
        status, headers, payload = oss.handle(
            method, self.path, dict(self.headers.items()), body
        )
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name, value)
        self.send_header("Content-Length", str(len(payload)))
        self.end_headers()
        if payload and method != "HEAD":
            self.wfile.write(payload)

    def do_PUT(self):
        self._serve("PUT")

    def do_POST(self):
        self._serve("POST")

    def do_DELETE(self):
        self._serve("DELETE")

    def do_GET(self):
        self._serve("GET")


# --------------------------------------------------------------------------- #
# fake ``oss2`` SDK module backed by the loopback OSS endpoint
# --------------------------------------------------------------------------- #
class FakeOss2Controller:
    """Injected fake ``oss2`` module + call recorder.

    This proves what the legacy upload chain hands to the oss2 API surface and
    the bytes actually transferred over loopback through this double.  It does
    NOT prove real Aliyun oss2 behaviour (signatures, retries, checkpoints,
    parallel resume, real multipart limits) -- see README.
    """

    def __init__(self, oss_url: str):
        self.oss_url = oss_url
        self.calls = []
        self.auths = []
        self.buckets = []
        self.part_infos = []
        self.put_chunk_size = 256 * 1024
        self.put_error = None
        self.put_progress_hook = None
        self.fail_init = False
        self.fail_upload_part_numbers = set()
        self.fail_complete = False
        self.fail_abort = False
        self.upload_part_hook = None
        self.resumable_mode = "ok"
        self.resumable_hook = None
        self.resumable_progress_hook = None
        self._lock = threading.Lock()

    def record(self, op, **fields):
        entry = {"op": op}
        entry.update(fields)
        with self._lock:
            self.calls.append(entry)
        return entry

    def ops(self):
        with self._lock:
            return [c["op"] for c in self.calls]

    def reset(self):
        with self._lock:
            self.calls.clear()
            self.auths.clear()
            self.buckets.clear()
            self.part_infos.clear()

    def install(self):
        controller = self
        oss2 = types.ModuleType("oss2")

        class StsAuth:
            def __init__(self, access_key_id, secret_access_key, session_token):
                self.access_key_id = access_key_id
                self.secret_access_key = secret_access_key
                self.session_token = session_token
                controller.auths.append(
                    {
                        "accessKeyID": access_key_id,
                        "secretAccessKey": secret_access_key,
                        "sessionToken": session_token,
                    }
                )
                controller.record(
                    "StsAuth",
                    accessKeyID=access_key_id,
                    sessionToken=session_token,
                )

        class PartInfo:
            def __init__(self, part_number, etag, size=None):
                self.part_number = part_number
                self.etag = etag
                self.size = size
                controller.part_infos.append(
                    {"part_number": part_number, "etag": etag, "size": size}
                )

        class _Result:
            def __init__(self, **kw):
                for key, value in kw.items():
                    setattr(self, key, value)

        class Bucket:
            def __init__(self, auth, endpoint, bucket_name, is_cname=False, **kw):
                self.auth = auth
                self.endpoint = endpoint
                self.bucket_name = bucket_name
                self.is_cname = is_cname
                controller.buckets.append(
                    {
                        "endpoint": endpoint,
                        "bucket_name": bucket_name,
                        "is_cname": is_cname,
                        "kwargs": kw,
                    }
                )
                controller.record(
                    "Bucket",
                    endpoint=endpoint,
                    bucket_name=bucket_name,
                    is_cname=is_cname,
                )

            def _url(self, key, query=None):
                base = controller.oss_url.rstrip("/")
                url = "%s/%s/%s" % (
                    base,
                    urllib.parse.quote(self.bucket_name, safe=""),
                    urllib.parse.quote(key, safe="/"),
                )
                if query:
                    url += "?" + urllib.parse.urlencode(query)
                return url

            def _headers(self, extra=None):
                headers = {
                    "x-oss-security-token": self.auth.session_token,
                    "Authorization": "OSS %s:fake-signature" % self.auth.access_key_id,
                }
                if extra:
                    headers.update(extra)
                return headers

            def _request(self, method, key, query=None, body=b"", extra_headers=None):
                data = body if method in ("PUT", "POST") else None
                req = urllib.request.Request(
                    self._url(key, query),
                    data=data,
                    headers=self._headers(extra_headers),
                    method=method,
                )
                with urllib.request.urlopen(req, timeout=30) as resp:
                    return resp.status, dict(resp.headers.items()), resp.read()

            def put_object(self, key, data, progress_callback=None, **kw):
                chunks = []
                progress_calls = []
                if hasattr(data, "read"):
                    try:
                        total = os.fstat(data.fileno()).st_size
                    except Exception:
                        total = 0
                    while True:
                        chunk = data.read(controller.put_chunk_size)
                        if not chunk:
                            break
                        chunks.append(chunk)
                        consumed = sum(len(c) for c in chunks)
                        progress_calls.append((consumed, total))
                        if progress_callback:
                            progress_callback(consumed, total)
                        if controller.put_progress_hook:
                            controller.put_progress_hook(consumed, total)
                else:
                    raw = bytes(data)
                    chunks.append(raw)
                    total = len(raw)
                    n = 0
                    while n < len(raw):
                        n = min(len(raw), n + controller.put_chunk_size)
                        progress_calls.append((n, total))
                        if progress_callback:
                            progress_callback(n, total)
                        if controller.put_progress_hook:
                            controller.put_progress_hook(n, total)
                body = b"".join(chunks)
                controller.record(
                    "put_object",
                    key=key,
                    size=len(body),
                    sha256=hashlib.sha256(body).hexdigest(),
                    progress_calls=progress_calls,
                )
                if controller.put_error is not None:
                    raise controller.put_error
                status, headers, _resp = self._request(
                    "PUT", key, body=body, extra_headers={"Content-Length": str(len(body))}
                )
                return _Result(status=status, etag=headers.get("ETag", ""))

            def init_multipart_upload(self, key):
                controller.record("init_multipart_upload", key=key)
                if controller.fail_init:
                    raise RuntimeError("mock init_multipart_upload failure")
                status, headers, resp = self._request("POST", key, query={"uploads": "" })
                root = ET.fromstring(resp.decode("utf-8"))
                upload_id = root.findtext("UploadId")
                return _Result(upload_id=upload_id, status=status)

            def upload_part(self, key, upload_id, part_number, data):
                body = bytes(data)
                entry = controller.record(
                    "upload_part",
                    key=key,
                    upload_id=upload_id,
                    part_number=part_number,
                    size=len(body),
                    sha256=hashlib.sha256(body).hexdigest(),
                )
                if controller.fail_upload_part_numbers and part_number in controller.fail_upload_part_numbers:
                    raise RuntimeError("mock upload_part failure")
                status, headers, _resp = self._request(
                    "PUT",
                    key,
                    query={"partNumber": str(part_number), "uploadId": upload_id},
                    body=body,
                    extra_headers={"Content-Length": str(len(body))},
                )
                etag = headers.get("ETag", "")
                entry["etag"] = etag
                if controller.upload_part_hook:
                    controller.upload_part_hook(key, upload_id, part_number, body)
                return _Result(status=status, etag=etag)

            def complete_multipart_upload(self, key, upload_id, parts):
                controller.record(
                    "complete_multipart_upload",
                    key=key,
                    upload_id=upload_id,
                    parts=[
                        {
                            "part_number": p.part_number,
                            "etag": p.etag,
                            "size": getattr(p, "size", None),
                        }
                        for p in parts
                    ],
                )
                if controller.fail_complete:
                    raise RuntimeError("mock complete_multipart_upload failure")
                nodes = [
                    "<Part><PartNumber>%d</PartNumber><ETag>%s</ETag></Part>"
                    % (p.part_number, p.etag)
                    for p in parts
                ]
                xml = (
                    "<CompleteMultipartUpload>%s</CompleteMultipartUpload>"
                    % "".join(nodes)
                ).encode("utf-8")
                status, headers, resp = self._request(
                    "POST",
                    key,
                    query={"uploadId": upload_id},
                    body=xml,
                    extra_headers={"Content-Length": str(len(xml))},
                )
                root = ET.fromstring(resp.decode("utf-8"))
                return _Result(status=status, etag=root.findtext("ETag") or "")

            def abort_multipart_upload(self, key, upload_id):
                controller.record(
                    "abort_multipart_upload", key=key, upload_id=upload_id
                )
                if controller.fail_abort:
                    raise RuntimeError("mock abort_multipart_upload failure")
                status, _headers, _resp = self._request(
                    "DELETE", key, query={"uploadId": upload_id}
                )
                return _Result(status=status)

            def _sdk_resumable_put(self, key, body):
                status, headers, _resp = self._request(
                    "PUT", key, body=body, extra_headers={"Content-Length": str(len(body))}
                )
                return _Result(status=status, etag=headers.get("ETag", ""))

        def resumable_upload(bucket, key, filename, progress_callback=None, num_threads=1, **kw):
            controller.record(
                "resumable_upload",
                key=key,
                filename=filename,
                num_threads=num_threads,
                kwargs=kw,
            )
            if controller.resumable_hook is not None:
                result = controller.resumable_hook(
                    bucket, key, filename, progress_callback, num_threads
                )
                controller.record("resumable_upload_returned", result=str(result))
                return result
            if controller.resumable_mode == "raise_generic":
                raise RuntimeError("mock resumable failure")
            if controller.resumable_mode == "raise_interrupted":
                raise InterruptedError("上传任务已取消")
            with open(filename, "rb") as handle:
                total = os.fstat(handle.fileno()).st_size
                chunks = []
                while True:
                    chunk = handle.read(controller.put_chunk_size)
                    if not chunk:
                        break
                    chunks.append(chunk)
                    consumed = sum(len(c) for c in chunks)
                    if progress_callback:
                        progress_callback(consumed, total)
                    if controller.resumable_progress_hook:
                        controller.resumable_progress_hook(consumed, total)
            body = b"".join(chunks)
            controller.record(
                "sdk_resumable_put",
                key=key,
                size=len(body),
                sha256=hashlib.sha256(body).hexdigest(),
            )
            return bucket._sdk_resumable_put(key, body)

        oss2.StsAuth = StsAuth
        oss2.Bucket = Bucket
        oss2.resumable_upload = resumable_upload
        oss2.models = types.SimpleNamespace(PartInfo=PartInfo)
        sys.modules["oss2"] = oss2
        return oss2


# --------------------------------------------------------------------------- #
# base test case
# --------------------------------------------------------------------------- #
class OssParityBase(unittest.TestCase):
    maxDiff = None

    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="gyp-oss-parity-")
        self.addCleanup(shutil.rmtree, self.tmp, True)

        self.oss = LoopbackOss()
        self.addCleanup(self.oss.stop)
        self.cloud = LoopbackCloud(self.oss.url)
        self.addCleanup(self.cloud.stop)

        self.legacy = load_legacy()
        self.fake_oss = FakeOss2Controller(self.oss.url)
        self.fake_oss.install()
        self.addCleanup(self._uninstall_oss2)

        self.fake_time = FakeTime()
        self._time_patcher = mock.patch.object(self.legacy.client, "time", self.fake_time)
        self._time_patcher.start()
        self.addCleanup(self._time_patcher.stop)

        self.guard = NetworkGuard()
        self.guard.__enter__()
        self.addCleanup(self._exit_guard)

        self.progress = []
        self.cloud.token_response = {
            "code": 0,
            "data": {
                "taskId": "task-1",
                "provider": 1,
                "creds": dict(FAKE_CREDS),
                "bucketName": "test-bucket",
                "endPoint": "oss.example.invalid",
                "fullEndPoint": self.oss.url,
                "objectPath": "objects/obj-1.bin",
            },
        }
        self.cloud.flash_response = {"code": 0, "data": {"canFlashUpload": False}}
        self.config_path = os.path.join(self.tmp, "config.json")
        with open(self.config_path, "w", encoding="utf-8") as handle:
            json.dump(
                {
                    "access_token": FAKE_ACCESS_TOKEN,
                    "refresh_token": "",
                    "sub": "user-oss-parity",
                    "expires_at": 4102444800,
                    "download_dir": os.path.join(self.tmp, "downloads").replace("\\", "/"),
                },
                handle,
            )
        self.client = self.legacy.client.GuangyapanClient(self.config_path)
        self.client.API_BASE = self.cloud.url
        # Never reachable on purpose; any accidental account/login call fails fast.
        self.client.ACCOUNT_BASE = "http://127.0.0.1:1"

    def _uninstall_oss2(self):
        if sys.modules.get("oss2") is not None:
            sys.modules.pop("oss2", None)

    def _exit_guard(self):
        attempted = list(self.guard.attempted)
        self.guard.__exit__(None, None, None)
        if attempted:
            self.fail("non-loopback network access attempted: %r" % (attempted,))

    def tearDown(self):
        self.assertEqual(
            self.cloud.unexpected,
            [],
            "unexpected cloud paths were called: %r" % (self.cloud.unexpected,),
        )
        for path in self.cloud.paths():
            self.assertIn(
                path, ALLOWED_CLOUD_PATHS,
                "upload judge must stay on upload-chain endpoints, saw %r" % (path,),
            )

    def disable_oss2(self):
        sys.modules.pop("oss2", None)
        sys.modules["oss2"] = None

    def make_file(self, relpath, size, seed="oss"):
        path = os.path.join(self.tmp, relpath)
        info = write_synthetic_file(path, size, seed)
        return path, info

    def progress_cb(self, event):
        self.progress.append(event)

    @property
    def safe_delivery(self):
        return safe_delivery_mode()

    def upload(
        self,
        file_path,
        parent_id="",
        custom_name=None,
        cancel_event=None,
        rate_limiter=None,
        progress_callback=None,
    ):
        return self.client.upload_file(
            file_path,
            parent_id=parent_id,
            custom_name=custom_name,
            progress_callback=self.progress_cb if progress_callback is None else progress_callback,
            cancel_event=cancel_event,
            rate_limiter=rate_limiter,
        )

    def upload_outcome(self, file_path, **kwargs):
        """Return (result, None) on success or (None, exception) on rejection."""
        try:
            return self.upload(file_path, **kwargs), None
        except Exception as exc:
            return None, exc

    def reset_records(self):
        self.progress.clear()
        self.cloud.reset()
        self.oss.reset()
        self.fake_oss.reset()
        self.fake_time.sleeps.clear()

    def assert_oss_auth_and_bucket(self):
        self.assertEqual(self.fake_oss.auths, [dict(FAKE_CREDS)])
        self.assertEqual(len(self.fake_oss.buckets), 1)
        bucket = self.fake_oss.buckets[0]
        self.assertEqual(bucket["bucket_name"], "test-bucket")
        self.assertIs(bucket["is_cname"], True)
        self.assertEqual(bucket["endpoint"], self.oss.url)


class ToggleEvent:
    """Cancellation event whose answer is driven by a predicate/counter."""

    def __init__(self, set_after=None):
        self._set = False
        self.calls = 0
        self.set_after = set_after

    def is_set(self):
        self.calls += 1
        if self.set_after is not None and self.calls >= self.set_after:
            self._set = True
        return self._set

    def set(self):
        self._set = True


class StubRateLimiter:
    """Deterministic upload rate limiter double recording ``consume`` calls."""

    def __init__(self, active=True, consume_result=True, on_consume=None):
        self.active = active
        self.consume_result = consume_result
        self.on_consume = on_consume
        self.consumed = []

    def consume(self, nbytes, is_cancelled=None):
        self.consumed.append(
            {
                "nbytes": nbytes,
                "is_cancelled_callable": callable(is_cancelled),
                "cancelled": bool(is_cancelled()) if callable(is_cancelled) else None,
            }
        )
        if self.on_consume is not None:
            result = self.on_consume(nbytes, is_cancelled)
            if result is not None:
                return result
        return self.consume_result
