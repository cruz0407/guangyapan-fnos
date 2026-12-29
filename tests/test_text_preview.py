"""Rust Web + CLI contract through an isolated TLS CONNECT fake; no real cloud."""

import hashlib
import json
import os
import subprocess
import sys
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from threading import Event
from typing import ClassVar

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from tests.parity.mock_cloud import FakeCloud
from tests.remaining_parity.harness import (
    base_config,
    make_temp_dir,
    pbkdf2_hash,
    start_server,
)

ROOT = Path(__file__).resolve().parents[1]
FIXTURE_ACCESS = "preview-test-token"

EXE = Path(
    os.environ.get(
        "PREVIEW_EXE",
        ROOT
        / "target/debug"
        / ("guangyapan-rs.exe" if os.name == "nt" else "guangyapan-rs"),
    )
).resolve()
RAW = "\ufeff中文\r\n<script>alert(1)</script>\x1b[31mprivate-text".encode()


class PreviewCloud(FakeCloud):
    blobs: ClassVar[dict[str, bytes]] = {
        "ok": RAW,
        "invalid": b"\xff\xfe",
        "empty": b"",
        "emoji": "😀".encode() * 100000,
        "extra": b"x",
        "long": b"y" * 200001,
        "large": b"x" * 1048577,
        "chunk": b"x" * 1048577,
    }

    def _respond(self, method, path, body):
        fid = str(body.get("fileId")) if isinstance(body, dict) else ""
        if path.endswith("/get_info_by_file_id"):
            failures = {
                "denied": 403,
                "no_access": 111,
                "deleted": 149,
                "limited": 127,
                "expired": 117,
            }
            if fid in failures:
                return {"code": failures[fid], "msg": "upstream-private-text"}
            return {
                "code": "0",
                "data": {
                    "fileId": fid,
                    "fileName": "x.PdF" if fid == "pdf" else "日志.log",
                    "fileSize": "2097152"
                    if fid in ("pdf", "big")
                    else len(self.blobs.get(fid, b""))
                    if fid not in ("large", "chunk")
                    else 1,
                    "resType": "2" if fid == "dir" else 1,
                },
            }
        if path.endswith("/get_res_download_url"):
            if fid == "no_link":
                return {"data": {}}
            if fid == "spoof":
                return {
                    "data": {"signedURL": "https://badguangyapan.com/private-signature"}
                }
            return {
                "data": {
                    "signedURL": f"https://api.guangyapan.com/blob/{fid}?sig=private-signature"
                }
            }
        return super()._respond(method, path, body)

    def _serve_tls(self, tls, connect_target):
        # Keep the existing TLS parser/recorder, replacing only blob responses.
        send = tls.sendall

        def reply(data):
            req = self.requests[-1]
            if not req["path"].startswith("/blob/"):
                return send(data)
            fid = req["path"].split("?")[0].split("/")[-1]
            raw = self.blobs.get(fid, b"")
            if fid == "redirect":
                return send(
                    b"HTTP/1.1 302 Found\r\nLocation: https://api.guangyapan.com/unexpected\r\nContent-Length: 0\r\n\r\n"
                )
            if fid == "chunk":
                return send(
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n100001\r\n"
                    + raw
                    + b"\r\n0\r\n\r\n"
                )
            send(
                f"HTTP/1.1 200 OK\r\nContent-Length: {len(raw)}\r\n\r\n".encode() + raw
            )

        tls.sendall = reply
        super()._serve_tls(tls, connect_target)


class Preview(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self, prefix="preview-")
        self.cloud = PreviewCloud()
        self.addCleanup(self.cloud.stop)
        self.cfg = base_config(
            self.tmp,
            access_token=FIXTURE_ACCESS,
            refresh_token="",
            expires_at=time.time() + 3600,
        )

    def start(self):
        self.server = start_server(
            self,
            self.tmp,
            cloud=self.cloud,
            config=self.cfg,
            target_exe=str(EXE),
            target_args=[],
        )

    def post(self, **body):
        return self.server.request("POST", "/api/files/text", body=body)

    def test_logout_between_info_and_link_stops_preview(self):
        entered, resume = Event(), Event()
        respond = self.cloud._respond

        def pause_metadata(method, path, body):
            if path.endswith('/get_info_by_file_id'):
                entered.set()
                resume.wait(5)
            return respond(method, path, body)

        self.cloud._respond = pause_metadata
        self.start()
        with ThreadPoolExecutor() as pool:
            pending = pool.submit(self.post, remote_id='ok')
            try:
                self.assertTrue(entered.wait(3))
                logout = self.server.request('POST', '/api/auth/logout', body={})
                self.assertEqual(logout.status, 200)
            finally:
                resume.set()
            self.assertEqual(pending.result().status, 401)
        paths = [r['path'] for r in self.cloud.snapshot()]
        self.assertFalse(any('/get_res_download_url' in p or '/blob/' in p for p in paths), paths)

    def test_web(self):
        self.start()
        r = self.post(remote_id="ok")
        self.assertEqual(r.status, 200)
        self.assertEqual(r.header("Cache-Control"), "no-store")
        self.assertEqual(
            r.json,
            {
                "artifact_id": "ok",
                "name": "日志.log",
                "bytes": len(RAW),
                "content": RAW.decode("utf-8-sig"),
                "sha256": hashlib.sha256(RAW).hexdigest(),
                "content_trust": "untrusted",
            },
        )
        self.assertEqual(
            self.cloud.requests[-2]["body"], {"fileId": "ok", "requestId": ""}
        )
        self.assertFalse(
            {"authorization", "did", "smid", "cookie"}
            & self.cloud.requests[-1]["headers"].keys()
        )
        self.assertEqual(self.post(remote_id="empty").json["content"], "")
        for key, code in [
            ("dir", "NOT_A_TEXT_FILE"),
            ("pdf", "NOT_A_TEXT_FILE"),
            ("invalid", "TEXT_DECODE_FAILED"),
            ("denied", "PERMISSION_DENIED"),
            ("no_access", "PERMISSION_DENIED"),
            ("deleted", "REMOTE_FILE_NOT_FOUND"),
            ("expired", "LOGIN_REQUIRED"),
            ("limited", "RATE_LIMITED"),
            ("spoof", "DOWNLOAD_FAILED"),
            ("no_link", "DOWNLOAD_URL_MISSING"),
            ("redirect", "DOWNLOAD_FAILED"),
        ] + [(k, "TEXT_LIMIT_EXCEEDED") for k in ["big", "long", "large", "chunk"]]:
            r = self.post(remote_id=key)
            self.assertGreaterEqual(r.status, 400, key)
            self.assertEqual(r.json["code"], code, key)
            self.assertNotIn("private-", r.text)
        self.assertFalse(any("/unexpected" in q["path"] for q in self.cloud.requests))
        for req in self.cloud.requests:
            if req["path"].endswith("/get_res_download_url"):
                self.assertNotIn(req["body"]["fileId"], ["pdf", "dir", "big", "denied"])
        logs = self.server.request("GET", "/api/logs?limit=500").text
        for private in ["private-text", "private-signature", "preview-test-token"]:
            self.assertNotIn(private, logs)

    def test_locked(self):
        self.cfg["web_password_hash"] = pbkdf2_hash("synthetic")
        self.start()
        response = self.post(remote_id="ok")
        self.assertEqual(response.status, 401)
        self.assertTrue(response.json["web_auth_required"])
        self.assertFalse(
            any(q["path"].endswith("/get_info_by_file_id") for q in self.cloud.requests)
        )

    def test_batch(self):
        self.start()
        for body in [
            {"remote_ids": ["ok"] * 11},
            {"remote_ids": []},
            {"remote_id": " "},
            {"remote_id": "a" * 41},
            {"remote_id": "x", "url": "http://localhost"},
        ]:
            self.assertEqual(self.post(**body).status, 400)
        self.assertFalse(
            any(q["path"].endswith("/get_info_by_file_id") for q in self.cloud.requests)
        )
        ten = self.post(remote_ids=["extra"] * 10)
        self.assertEqual(
            [i["result"]["content"] for i in ten.json["items"]], ["x"] * 10
        )
        r = self.post(remote_ids=["invalid", "emoji", "extra"])
        self.assertEqual(r.status, 200)
        items = r.json["items"]
        self.assertEqual(items[0]["code"], "TEXT_DECODE_FAILED")
        self.assertEqual(len(items[1]["result"]["content"]), 100000)
        self.assertEqual(items[2]["code"], "TEXT_LIMIT_EXCEEDED")

    def test_cli(self):
        cfg = Path(self.tmp) / "test.json"
        cfg.write_text(json.dumps(self.cfg), encoding="utf8")

        def run(*ids):
            return subprocess.run(
                [EXE, "return-text", *ids],
                cwd=self.tmp,
                env=dict(
                    os.environ,
                    CONFIG_PATH=str(cfg),
                    GUANGYAPAN_TEST_CLOUD_PROXY=self.cloud.url,
                    GUANGYAPAN_TEST_CLOUD_CA_FILE=self.cloud.ca_file,
                ),
                check=False,
                capture_output=True,
                timeout=15,
            )

        ok = run("ok")
        self.assertEqual(ok.returncode, 0, ok.stderr)
        self.assertNotIn(b"\x1b", ok.stdout)
        self.assertEqual(json.loads(ok.stdout)["content"], RAW.decode("utf-8-sig"))
        mixed = run("ok", "invalid")
        self.assertNotEqual(mixed.returncode, 0)
        self.assertNotIn(b"private-", mixed.stderr)
        self.assertEqual(
            json.loads(mixed.stdout)["items"][1]["code"], "TEXT_DECODE_FAILED"
        )
        bad = run("denied")
        self.assertNotEqual(bad.returncode, 0)
        self.assertIn(b"PERMISSION_DENIED", bad.stderr)
        self.assertNotIn(b"private-", bad.stderr + bad.stdout + cfg.read_bytes())


if __name__ == "__main__":
    unittest.main()
