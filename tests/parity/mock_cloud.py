"""Local TLS-intercepting fake cloud for integration tests.

Generates a throwaway CA + server certificate, starts a local HTTP CONNECT
proxy that terminates TLS for api.guangyapan.com/account.guangyapan.com, and
returns deterministic JSON responses while recording every request.  This lets
the legacy app run unmodified through its public HTTP entry with all cloud
traffic isolated to this process.
"""

# ruff: noqa: S104, S110, S105, S603

import contextlib
import datetime
import http.server
import json
import os
import shutil
import socketserver
import ssl
import tempfile
import threading
import urllib.parse

from cryptography import x509
from cryptography.hazmat.primitives import hashes, serialization
from cryptography.hazmat.primitives.asymmetric import rsa
from cryptography.x509.oid import NameOID


class FakeCloud:
    def __init__(self):
        self.dir = tempfile.mkdtemp(prefix="gyp-fakecloud-")
        self.ca_file = os.path.join(self.dir, "ca.pem")
        self.server_cert = os.path.join(self.dir, "server.pem")
        self.server_key = os.path.join(self.dir, "server.key")
        self._generate_certs()
        self.resolve_data = {
            "btResInfo": {
                "fileName": "ABC-123.mp4",
                "subfilesNum": 1,
                "subfiles": [
                    {"fileIndex": 0, "fileName": "ABC-123.mp4", "fileSize": 10}
                ],
            }
        }
        self.resolve_error: str | None = None
        self.create_error: str | None = None
        self.create_dir_error: str | None = None
        self.file_list_error: str | None = None
        self.list_error: str | None = None
        self.deleted = []
        self.retried = []
        self.tasks = []
        self.folders = {}
        self.download_files = {}
        self.download_requests = []
        self.file_list_requests = []
        self._task_seq = 0
        self._folder_seq = 0
        self.requests = []
        self._lock = threading.Lock()
        self._socket = None
        self._thread = None
        self.port = 0
        self._download_server = None
        self._download_thread = None
        self.download_port = 0
        self._start_proxy()
        self._start_download_server()

    # ------------------------------------------------------------------
    # certificates
    # ------------------------------------------------------------------
    def _generate_certs(self):
        now = datetime.datetime.now(datetime.UTC)
        ca_key = rsa.generate_private_key(public_exponent=65537, key_size=2048)
        ca_name = x509.Name([x509.NameAttribute(NameOID.COMMON_NAME, "Parity Test CA")])
        ca_cert = (
            x509.CertificateBuilder()
            .subject_name(ca_name)
            .issuer_name(ca_name)
            .public_key(ca_key.public_key())
            .serial_number(x509.random_serial_number())
            .not_valid_before(now - datetime.timedelta(days=1))
            .not_valid_after(now + datetime.timedelta(days=30))
            .add_extension(x509.BasicConstraints(ca=True, path_length=None), critical=True)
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
            .add_extension(
                x509.SubjectAlternativeName(
                    [
                        x509.DNSName("api.guangyapan.com"),
                        x509.DNSName("account.guangyapan.com"),
                    ]
                ),
                critical=False,
            )
            .sign(ca_key, hashes.SHA256())
        )
        with open(self.ca_file, "wb") as handle:
            handle.write(ca_cert.public_bytes(serialization.Encoding.PEM))
        with open(self.server_cert, "wb") as handle:
            handle.write(server_cert.public_bytes(serialization.Encoding.PEM))
        with open(self.server_key, "wb") as handle:
            handle.write(
                server_key.private_bytes(
                    serialization.Encoding.PEM,
                    serialization.PrivateFormat.TraditionalOpenSSL,
                    serialization.NoEncryption(),
                )
            )

    # ------------------------------------------------------------------
    # proxy server
    # ------------------------------------------------------------------
    @property
    def url(self):
        return f"http://127.0.0.1:{self.port}"

    def _start_proxy(self):
        cloud = self

        class Handler(socketserver.BaseRequestHandler):
            def handle(self):
                sock = self.request
                try:
                    sock.settimeout(10)
                    head = b""
                    while b"\r\n\r\n" not in head and len(head) < 65536:
                        chunk = sock.recv(4096)
                        if not chunk:
                            return
                        head += chunk
                    first = head.split(b"\r\n", 1)[0].decode("latin-1", "replace")
                    if not first.upper().startswith("CONNECT "):
                        sock.sendall(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                        return
                    target = first.split(" ", 1)[1].split(" ", 1)[0]
                    sock.sendall(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
                    context.load_cert_chain(cloud.server_cert, cloud.server_key)
                    tls = context.wrap_socket(sock, server_side=True)
                    import contextlib
                    try:
                        cloud._serve_tls(tls, target)
                    finally:
                        with contextlib.suppress(Exception):
                            tls.close()
                except Exception:
                    return

        class Server(socketserver.ThreadingTCPServer):
            allow_reuse_address = True
            daemon_threads = True

        self._socket = Server(("127.0.0.1", 0), Handler)
        self.port = self._socket.server_address[1]
        self._thread = threading.Thread(target=self._socket.serve_forever, daemon=True)
        self._thread.start()

    @property
    def download_base(self):
        return f"http://127.0.0.1:{self.download_port}"

    def _start_download_server(self):
        cloud = self

        class DownloadHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def log_message(self, format, *args):
                return

            def do_GET(self):
                parsed = urllib.parse.urlparse(self.path)
                prefix = "/download/"
                file_id = urllib.parse.unquote(parsed.path[len(prefix):]) if parsed.path.startswith(prefix) else ""
                with cloud._lock:
                    cloud.download_requests.append({"file_id": file_id, "path": self.path})
                data = cloud.download_files.get(file_id)
                if data is None:
                    body = b'{"error":"missing-synthetic-file"}'
                    self.send_response(404)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("Content-Length", str(len(body)))
                    self.end_headers()
                    with contextlib.suppress(Exception):
                        self.wfile.write(body)
                    return
                self.send_response(200)
                self.send_header("Content-Type", "application/octet-stream")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                with contextlib.suppress(Exception):
                    self.wfile.write(data)

        self._download_server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), DownloadHandler)
        self.download_port = self._download_server.server_address[1]
        self._download_thread = threading.Thread(
            target=self._download_server.serve_forever, daemon=True
        )
        self._download_thread.start()

    def _serve_tls(self, tls, connect_target):
        buf = b""
        while True:
            while b"\r\n\r\n" not in buf:
                chunk = tls.recv(4096)
                if not chunk:
                    return
                buf += chunk
            head, rest = buf.split(b"\r\n\r\n", 1)
            lines = head.decode("latin-1", "replace").split("\r\n")
            parts = lines[0].split(" ")
            if len(parts) < 2:
                return
            method, path = parts[0], parts[1]
            headers = {}
            for line in lines[1:]:
                if ":" in line:
                    key, value = line.split(":", 1)
                    headers[key.strip().lower()] = value.strip()
            length = int(headers.get("content-length", "0") or 0)
            while len(rest) < length:
                chunk = tls.recv(4096)
                if not chunk:
                    return
                rest += chunk
            body, buf = rest[:length], rest[length:]
            parsed = None
            if body:
                try:
                    parsed = json.loads(body.decode("utf-8"))
                except Exception:
                    parsed = body.decode("utf-8", "replace")
            with self._lock:
                self.requests.append(
                    {
                        "connect": connect_target,
                        "method": method,
                        "path": path,
                        "headers": headers,
                        "body": parsed,
                    }
                )
            payload = self._respond(method, path, parsed)
            data = json.dumps(payload, ensure_ascii=False).encode("utf-8")
            response = (
                b"HTTP/1.1 200 OK\r\n"
                b"Content-Type: application/json; charset=utf-8\r\n"
                + f"Content-Length: {len(data)}\r\n".encode("ascii")
                + b"Connection: keep-alive\r\n\r\n"
                + data
            )
            tls.sendall(response)

    def _respond(self, method, path, body):
        if path.endswith("/cloudcollection/v1/resolve_res"):
            if self.resolve_error:
                return {"code": 1, "msg": self.resolve_error}
            return {"code": 0, "data": self.resolve_data}
        if path.endswith("/cloudcollection/v1/create_task"):
            if self.create_error:
                return {"code": 1, "msg": self.create_error}
            self._task_seq += 1
            task_id = f"ct-{self._task_seq}"
            return {"code": 0, "data": {"taskId": task_id}}
        if path.endswith("/cloudcollection/v1/list_task"):
            if self.list_error:
                return {"code": 1, "msg": self.list_error}
            return {
                "code": 0,
                "data": {"list": list(self.tasks), "total": len(self.tasks)},
            }
        if path.endswith("/userres/v1/file/get_file_list"):
            parent_id = str((body or {}).get("parentId") or "")
            self.file_list_requests.append(parent_id)
            if self.file_list_error:
                return {"code": 1, "msg": self.file_list_error}
            children = list(self.folders.get(parent_id, []))
            return {
                "code": 0,
                "data": {"list": children, "total": len(children)},
            }
        if path.endswith("/cloudcollection/v2/retry_task"):
            self.retried.append(body)
            task_ids = (body or {}).get("taskIds") or []
            for task in self.tasks:
                if task.get("taskId") in task_ids:
                    task.pop("errCode", None)
                    task["status"] = 1
            return {"code": 0, "data": {}}
        if path.endswith("/cloudcollection/v2/delete_task"):
            self.deleted.append(body)
            return {"code": 0, "data": {}}
        if path.endswith("/userres/v1/file/create_dir"):
            if self.create_dir_error:
                return {"code": 1, "msg": self.create_dir_error}
            parent_id = str((body or {}).get("parentId") or "")
            name = str((body or {}).get("name") or (body or {}).get("dirName") or "")
            children = self.folders.setdefault(parent_id, [])
            for item in children:
                if (item.get("fileName") == name or item.get("name") == name) and (
                    item.get("resType") == 2 or item.get("isDir")
                ):
                    return {"code": 0, "data": {"fileId": str(item.get("fileId") or "")}}
            self._folder_seq += 1
            folder_id = f"dir-{self._folder_seq}"
            children.append({"fileId": folder_id, "fileName": name, "name": name, "resType": 2, "fileSize": 0})
            return {"code": 0, "data": {"fileId": folder_id}}
        if path.endswith("/userres/v1/get_res_download_url"):
            file_id = str((body or {}).get("fileId") or "")
            url = f"{self.download_base}/download/{urllib.parse.quote(file_id)}"
            return {"code": 0, "data": {"signedURL": url}}
        return {"code": 1, "msg": f"mock unknown path: {path}"}

    def snapshot(self):
        with self._lock:
            return list(self.requests)

    def count(self, suffix):
        return sum(1 for item in self.snapshot() if item["path"].endswith(suffix))

    def paths(self):
        return [item["path"] for item in self.snapshot()]

    def stop(self):
        for server in (self._socket, self._download_server):
            if server is not None:
                try:
                    server.shutdown()
                    server.server_close()
                except Exception:
                    pass
        self._socket = None
        self._download_server = None
        shutil.rmtree(self.dir, ignore_errors=True)
