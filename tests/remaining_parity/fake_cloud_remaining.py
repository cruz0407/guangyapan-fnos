"""Loopback TLS fake cloud extension for the remaining-interface parity judge.

Subclass of the frozen tests/parity/mock_cloud.FakeCloud: the throwaway CA,
CONNECT TLS proxy and loopback download endpoint stay identical.  This subclass
only adds the additional legacy endpoints needed by the remaining public routes
(user/assets, file/trash operations, offline task controls, torrent resolve)
and a small Range-capable loopback upstream for STRM proxy checks.

No real cloud, credential, OSS or NAS endpoint is ever contacted.
"""

# ruff: noqa

import contextlib
import datetime
import http.server
import ssl
import threading
import urllib.parse
from typing import Any, Callable, Optional

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import ExtendedKeyUsageOID, NameOID

from tests.parity.mock_cloud import FakeCloud


class RemainingFakeCloud(FakeCloud):
    def __init__(self):
        super().__init__()
        self.profile = {
            "sub": "synth-user-1",
            "name": "Synthetic User",
            "nickname": "Synthetic User",
            "vip": 1,
            "phone": "138****0000",
        }
        self.assets = {"code": 0, "data": {"capacity": 1000, "used": 10, "vip": 1}}
        self.assets_error: Optional[str] = None
        self.file_pages: dict = {}  # parent_id -> list | page -> list
        self.trash_list: list = []
        self.trash_error: Optional[str] = None
        self.create_dir_error: Optional[str] = None
        self.delete_error: Optional[str] = None
        self.move_error: Optional[str] = None
        self.download_url_error: Optional[str] = None
        self.download_url_duration = 1800
        self.pause_error: Optional[dict] = None
        self.torrent_resolve: dict = {}
        self.torrent_error: Optional[str] = None
        self.upload_token_response: dict = {"code": 156, "data": {"fileId": "uploaded-1"}}
        self.upload_token_error: Optional[str] = None
        self.github_release: dict = {
            "tag_name": "v1.2.19",
            "html_url": "https://github.com/cruz0407/guangyapan-fnos/releases/tag/v1.2.19",
            "name": "v1.2.19",
            "body": "synthetic release notes",
            "published_at": "2025-12-01T00:00:00Z",
        }
        self.created_tasks = []
        # Cloud-add list_task contract overrides (1.3.35 large-file fix):
        # `list_task_payload` replaces the whole `data` object (e.g. a live
        # statusCounts-only empty answer), `list_task_pages` serves successive
        # cursor pages, and every request body is recorded here.
        self.list_task_payload: Optional[dict] = None
        self.list_task_pages: list = []
        self.list_task_requests: list = []
        self.paused = []
        self.recycled = []
        self.cleared_recycle = []
        self.moved_alt = []
        self._dir_seq = 0
        self.download_url_override: Optional[Callable[[str], str]] = None

    # ------------------------------------------------------------------
    # certificate with the extra GitHub API SAN used by /api/version/check
    # ------------------------------------------------------------------
    def _generate_certs(self):
        # Python 3.13+ / Ubuntu 26.04 enables VERIFY_X509_STRICT by default:
        # the throwaway CA and leaf must carry SKI/AKI, KeyUsage and
        # BasicConstraints (and leaf EKU) or urllib rejects the TLS handshake.
        now = datetime.datetime.now(datetime.UTC)
        ca_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Remaining Parity CA")])
        ca_ski = x509.SubjectKeyIdentifier.from_public_key(ca_key.public_key())
        ca_cert = (
            x509.CertificateBuilder()
            .subject_name(ca_name)
            .issuer_name(ca_name)
            .public_key(ca_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(days=1))
            .not_valid_after(now + datetime.timedelta(days=30))
            .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
            .add_extension(
                x509.KeyUsage(
                    digital_signature=True,
                    content_commitment=False,
                    key_encipherment=False,
                    data_encipherment=False,
                    key_agreement=False,
                    key_cert_sign=True,
                    crl_sign=True,
                    encipher_only=False,
                    decipher_only=False,
                ),
                critical=True,
            )
            .add_extension(ca_ski, critical=False)
            .add_extension(
                x509.AuthorityKeyIdentifier.from_issuer_public_key(
                    ca_key.public_key()
                ),
                critical=False,
            )
            .sign(ca_key, hashes.SHA256())
        )
        server_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        server_name = x509.Name(
            [x509.NameAttribute(NameOID.COMMON_NAME, "api.guangyapan.com")]
        )
        server_cert = (
            x509.CertificateBuilder()
            .subject_name(server_name)
            .issuer_name(ca_name)
            .public_key(server_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(days=1))
            .not_valid_after(now + datetime.timedelta(days=30))
            .add_extension(x509.BasicConstraints(ca=False, path_length=None), critical=True)
            .add_extension(
                x509.KeyUsage(
                    digital_signature=True,
                    content_commitment=False,
                    key_encipherment=True,
                    data_encipherment=False,
                    key_agreement=False,
                    key_cert_sign=False,
                    crl_sign=False,
                    encipher_only=False,
                    decipher_only=False,
                ),
                critical=True,
            )
            .add_extension(
                x509.ExtendedKeyUsage([ExtendedKeyUsageOID.SERVER_AUTH]),
                critical=False,
            )
            .add_extension(
                x509.SubjectKeyIdentifier.from_public_key(server_key.public_key()),
                critical=False,
            )
            .add_extension(
                x509.AuthorityKeyIdentifier.from_issuer_public_key(
                    ca_key.public_key()
                ),
                critical=False,
            )
            .add_extension(
                x509.SubjectAlternativeName([
                    x509.DNSName("api.guangyapan.com"),
                    x509.DNSName("account.guangyapan.com"),
                    x509.DNSName("api.github.com"),
                ]),
                critical=False,
            )
            .sign(ca_key, hashes.SHA256())
        )
        with open(self.ca_file, "wb") as handle:
            handle.write(ca_cert.public_bytes(serialization.Encoding.PEM))
        with open(self.server_cert, "wb") as handle:
            handle.write(server_cert.public_bytes(serialization.Encoding.PEM))
        with open(self.server_key, "wb") as handle:
            handle.write(server_key.private_bytes(
                serialization.Encoding.PEM,
                serialization.PrivateFormat.TraditionalOpenSSL,
                serialization.NoEncryption(),
            ))

    # ------------------------------------------------------------------
    # TLS response router
    # ------------------------------------------------------------------
    def _respond(self, method, path, body):
        data = body if isinstance(body, dict) else {}
        if path.endswith("/v1/user/me"):
            return dict(self.profile)
        if path.endswith("/assets/v1/get_assets"):
            if self.assets_error:
                return {"code": 1, "msg": self.assets_error, "data": {}}
            return dict(self.assets)
        if path.endswith("/userres/v1/file/get_file_list"):
            if data.get("dirType") == 4:
                if self.trash_error:
                    return {"code": 1, "msg": self.trash_error}
                return {"code": 0, "data": {
                    "list": list(self.trash_list),
                    "total": len(self.trash_list),
                }}
            if self.list_error:
                return {"code": 1, "msg": self.list_error}
            parent = str(data.get("parentId") or "")
            page = int(data.get("page") or 0)
            pages = self.file_pages.get(parent, [])
            if isinstance(pages, dict):
                page_items = list(pages.get(page, []))
                total = sum(len(v) for v in pages.values())
            else:
                page_items = list(pages)
                total = len(page_items)
            return {"code": 0, "data": {"list": page_items, "total": total}}
        if path.endswith("/userres/v1/file/create_dir"):
            if self.create_dir_error:
                return {"code": 1, "msg": self.create_dir_error}
            self._dir_seq += 1
            fid = f"dir-{self._dir_seq}"
            return {"code": 0, "msg": "success", "data": {"fileId": fid}}
        if path.endswith("/userres/v1/file/move_file"):
            if self.move_error:
                return {"code": 1, "msg": self.move_error}
            return {"code": 0, "data": {}}
        if path.endswith("/nd.bizuserres.s/v1/file/move_file"):
            self.moved_alt.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v1/file/delete_file"):
            if self.delete_error:
                return {"code": 1, "msg": self.delete_error}
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v1/file/recycle_file"):
            self.recycled.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v1/file/clear_recycle_bin"):
            self.cleared_recycle.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v1/get_task_status"):
            return {"code": 0, "data": {"status": 2}}
        if path.endswith("/userres/v1/get_res_download_url"):
            if self.download_url_error:
                return {"code": 1, "msg": self.download_url_error}
            file_id = str(data.get("fileId") or "")
            if self.download_url_override:
                url = self.download_url_override(file_id)
            else:
                url = f"{self.download_base}/download/{urllib.parse.quote(file_id)}"
            return {"code": 0, "data": {
                "signedURL": url,
                "urlDuration": self.download_url_duration,
            }}
        if path.endswith("/cloudcollection/v1/resolve_res"):
            if self.resolve_error:
                return {"code": 1, "msg": self.resolve_error}
            return {"code": 0, "data": self.resolve_data}
        if path.endswith("/cloudcollection/v1/resolve_torrent"):
            if self.torrent_error:
                return {"code": 1, "msg": self.torrent_error}
            return {"code": 0, "data": self.torrent_resolve}
        if path.endswith("/cloudcollection/v1/create_task"):
            if self.create_error:
                return {"code": 1, "msg": self.create_error}
            self._task_seq += 1
            task_id = f"ct-{self._task_seq}"
            self.created_tasks.append(body)
            return {"code": 0, "data": {"taskId": task_id}}
        if path.endswith("/cloudcollection/v1/list_task"):
            self.list_task_requests.append(body)
            if self.list_error:
                return {"code": 1, "msg": self.list_error}
            if self.list_task_pages:
                return {"code": 0, "data": self.list_task_pages.pop(0)}
            if self.list_task_payload is not None:
                return {"code": 0, "data": self.list_task_payload}
            return {"code": 0, "data": {
                "list": list(self.tasks),
                "total": len(self.tasks),
            }}
        if path.endswith("/cloudcollection/v2/delete_task"):
            self.deleted.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/cloudcollection/v2/retry_task"):
            self.retried.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/cloudcollection/v2/pause_task"):
            self.paused.append(body)
            if self.pause_error:
                return self.pause_error
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v2/get_res_center_token"):
            if self.upload_token_error:
                return {"code": 1, "msg": self.upload_token_error}
            return dict(self.upload_token_response)
        # Serve the synthetic GitHub latest-release payload for both the Rust
        # repo owner (cruz0407) and the sealed legacy target's frozen owner;
        # tests assert the exact requested owner for the active target.
        if path.endswith("/guangyapan-fnos/releases/latest"):
            return dict(self.github_release)
        return super()._respond(method, path, body)


class RangeDownloadServer:
    """Loopback upstream with Range/HEAD support for STRM proxy assertions."""

    def __init__(self, payload=b"0123456789abcdef", content_type="video/mp4"):
        self.payload = payload
        self.content_type = content_type
        self.requests = []
        self._lock = threading.Lock()
        self._server = None
        self._thread = None
        self.port = 0
        self._start()

    def _start(self):
        owner = self

        class Handler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format, *args):
                return

            def _respond(self, is_head):
                with owner._lock:
                    owner.requests.append({
                        "method": self.command,
                        "path": self.path,
                        "range": self.headers.get("Range"),
                    })
                total = len(owner.payload)
                range_hdr = self.headers.get("Range")
                status = 200
                body = owner.payload
                content_range = None
                accept_ranges = "bytes"
                if range_hdr and range_hdr.startswith("bytes="):
                    spec = range_hdr.split("=", 1)[1].split(",", 1)[0].strip()
                    start_s, _, end_s = spec.partition("-")
                    try:
                        start = int(start_s) if start_s else 0
                        end = int(end_s) if end_s else total - 1
                    except ValueError:
                        start, end = 0, total - 1
                    if start >= total or end < start:
                        self.send_response(416)
                        self.send_header("Content-Range", f"bytes */{total}")
                        self.send_header("Content-Length", "0")
                        self.end_headers()
                        return
                    end = min(end, total - 1)
                    status = 206
                    body = owner.payload[start:end + 1]
                    content_range = f"bytes {start}-{end}/{total}"
                self.send_response(status)
                self.send_header("Content-Type", owner.content_type)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Accept-Ranges", accept_ranges)
                self.send_header("ETag", '"synthetic-etag-1"')
                self.send_header("Last-Modified", "Mon, 01 Dec 2025 00:00:00 GMT")
                if content_range:
                    self.send_header("Content-Range", content_range)
                self.end_headers()
                if not is_head:
                    with contextlib.suppress(Exception):
                        self.wfile.write(body)

            def do_GET(self):
                self._respond(False)

            def do_HEAD(self):
                self._respond(True)

        self._server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.port = self._server.server_address[1]
        self._thread = threading.Thread(
            target=self._server.serve_forever, daemon=True
        )
        self._thread.start()

    @property
    def base(self):
        return f"http://127.0.0.1:{self.port}"

    def stop(self):
        if self._server is not None:
            with contextlib.suppress(Exception):
                self._server.shutdown()
                self._server.server_close()
            self._server = None