"""Rust public Web + CLI through isolated TLS FakeCloud, never production."""
import json
import secrets
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from tests.cli_audit.harness import cloud_env, run_cli, rust_binary, target_kind
from tests.parity.mock_cloud import FakeCloud
from tests.remaining_parity.harness import (
    base_config,
    make_temp_dir,
    pbkdf2_hash,
    start_server,
)


class FilesCloud(FakeCloud):
    def __init__(self):
        self.calls = []
        self.hold = threading.Event()
        self.release = threading.Event()
        super().__init__()

    def _respond(self, method, path, body):
        self.calls.append((method, path, body))
        if path == '/v1/auth/token':
            return {'access_token': secrets.token_hex(16), 'expires_in': 7200}
        if path == '/userres/v1/file/rename':
            if body['fileId'] == 'hold':
                self.hold.set()
                self.release.wait(3)
            if body['fileId'] == 'expired':
                return {'code': '117', 'msg': 'private-marker'}
            if body['fileId'] == 'ambiguous':
                return {'code': 101, 'msg': 'private-marker'}
            if body['fileId'] == 'taken':
                return {'code': '160', 'msg': 'private-marker'}
            return {'code': None, 'msg': 'private-marker'}
        if path == '/userres/v1/file/copy_file':
            fid, = body['fileIds']
            if fid == 'unknown':
                return {'code': 0, 'data': {}}
            return {'data': {'taskId': 'job-' + fid}}
        if path == '/userres/v1/get_task_status':
            return {'data': {'status': '3' if body['taskId'] == 'job-bad' else 2,
                             'detail': {'msg': 'private-marker'}}}
        if path == '/userres/v1/file/get_file_detail':
            fid = body['fileId']
            if fid == 'gone':
                return {'code': 146, 'msg': 'private-marker'}
            if fid == 'denied':
                return {'code': 123, 'msg': 'private-marker'}
            return {'code': '0', 'data': {'fileInfo': {
                'fileId': fid, 'fileName': 'folder', 'resType': 2, 'fileSize': 0,
                'ctime': 123, 'thumbnail': 'private-marker'},
                'sizeInfo': {'size': 42, 'subFileCount': 1, 'extra': 'private-marker'}}}
        return super()._respond(method, path, body)


class Organize(unittest.TestCase):
    def setUp(self):
        self.tmp = make_temp_dir(self)
        self.cloud = FilesCloud()
        self.addCleanup(self.cloud.stop)
        self.cfg = base_config(self.tmp, access_token=secrets.token_hex(16),
                               refresh_token='', expires_at=4102444800)

    def start(self):
        self.server = start_server(self, self.tmp, cloud=self.cloud, config=self.cfg,
                                   target_exe=str(rust_binary()), target_args=[])

    def post(self, op, body, status=200):
        r = self.server.request('POST', '/api/files/' + op, body=body)
        self.assertEqual(r.status, status)
        self.assertNotIn('private-marker', str(r.json))
        return r.json

    def test_permission(self):
        self.cfg['web_password_hash'] = pbkdf2_hash(secrets.token_hex(8))
        self.start()
        for op in ['rename', 'copy', 'copy-status', 'detail']:
            self.post(op, {}, 401)
        self.assertFalse(self.cloud.calls)

    def test_logout_during_batch(self):
        self.start()
        with ThreadPoolExecutor() as pool:
            future = pool.submit(self.post, 'rename', {'items': [
                {'fileId': 'hold', 'newName': 'first'},
                {'fileId': 'after', 'newName': 'next'}]})
            self.assertTrue(self.cloud.hold.wait(3))
            try:
                self.assertEqual(self.server.request('POST', '/api/auth/logout', body={}).status, 200)
            finally:
                self.cloud.release.set()
            result = future.result()['results']
        self.assertEqual(self.cloud.count('/rename'), 1)
        self.assertEqual(result[1]['code'], 'ACCESS_DENIED')
        self.post('detail', {'fileId': 'after'}, 403)

    def test_auth_and_write_uncertainty(self):
        self.cfg['refresh_token'] = secrets.token_hex(16)
        self.start()
        body = {'fileId': 'expired', 'newName': 'new'}
        r = self.post('rename', body)
        self.assertFalse(r['success'])
        self.assertEqual(self.cloud.count('/v1/auth/token'), 1)
        self.assertEqual(self.cloud.count('/rename'), 2)
        r = self.post('rename', {'fileId': 'ambiguous', 'newName': 'test'})
        self.assertEqual(r['results'][0]['state'], 'unknown')
        self.assertEqual(self.cloud.count('/rename'), 3)
        self.assertEqual(self.server.request('POST', '/api/files/rename', body=body,
                         headers={'Content-Type': 'text/plain'}).status, 415)

    def test_web(self):
        self.start()
        one = {'fileId': 'file', 'newName': '新名'}
        self.post('rename', {'items': [one, {'fileId': 'dir', 'newName': 'con.txt'}]}, 400)
        self.post('copy', {'fileIds': ['file']}, 400)
        self.post('copy', {'fileIds': ['dir'], 'targetParentId': 'dir'}, 400)
        self.post('copy', {'fileIds': ['file', 'file'], 'targetParentId': 'dest'}, 400)
        self.post('copy', {'fileId': 'file', 'targetParentId': '*'}, 400)
        self.post('rename', {'fileId': 'file', 'newName': 'a' * 256}, 400)
        self.post('rename', {'items': [one, one]}, 400)
        self.post('copy-status', {'taskId': ''}, 400)
        self.post('detail', {'fileIds': [None]}, 400)
        self.assertFalse(self.cloud.calls)
        r = self.post('rename', {'items': [one, {'fileId': 'taken', 'newName': 'test'}]})
        self.assertFalse(r['success'])
        self.assertEqual(r['results'][1]['code'], 'REMOTE_TARGET_CONFLICT')
        self.assertEqual(self.cloud.calls[0], ('POST', '/userres/v1/file/rename', one))
        headers = self.cloud.snapshot()[0]['headers']
        self.assertEqual(headers.get('av'), '1.0.3')
        self.assertTrue(headers.get('did') and headers['did'] == headers.get('x-device-id'))
        r = self.post('copy', {'fileIds': ['file', 'bad', 'unknown'], 'targetParentId': ''})
        self.assertEqual([x['state'] for x in r['results']], ['submitted', 'submitted', 'unknown'])
        self.assertEqual(self.cloud.calls[2][2], {'fileIds': ['file'], 'parentId': ''})
        self.assertEqual(self.cloud.count('/copy_file'), 3)
        for task, expected in [('job-file', 'completed'), ('job-bad', 'failed')]:
            r = self.post('copy-status', {'taskId': task})
            self.assertEqual(r['results'][0]['state'], expected)
        r = self.post('detail', {'fileIds': ['dir', 'gone', 'denied']})['results']
        self.assertEqual(r[0]['sizeInfo'], {'size': 42, 'subFileCount': 1})
        self.assertEqual(r[1]['code'], 'REMOTE_FILE_NOT_FOUND')
        self.assertIn('权限', r[2]['error'])
        logs = self.server.request('GET', '/api/logs?category=system&limit=500').json
        self.assertIn('重命名', str(logs))
        self.assertNotIn('private-marker', str(logs))
        self.assertNotIn('新名', str(logs))

    def test_cli(self):
        self.assertEqual(target_kind(), 'rust')
        cfg = Path(self.tmp) / 'config.json'
        cfg.write_text(json.dumps(self.cfg), encoding='utf-8')
        for args, expected, ok in [(['rename', 'file', '新名', 'taken', 'name'], 'REMOTE_TARGET_CONFLICT', False),
                                   (['detail', 'file', 'dir'], 'subFileCount', True),
                                   (['copy', 'file', 'dir', '-d', 'dest'], 'job-dir', True),
                                   (['copy-status', 'job-dir'], 'completed', True)]:
            res = run_cli(args, self.tmp, extra_env={**cloud_env(self.cloud), 'CONFIG_PATH': str(cfg)})
            self.assertIn(expected, res.stdout, res.stderr)
            self.assertEqual(res.returncode == 0, ok)
            self.assertNotIn('private-marker', res.stdout + res.stderr)
        self.assertEqual(self.cloud.calls[-2][2], {'fileIds': ['dir'], 'parentId': 'dest'})
        env = {**cloud_env(self.cloud), 'CONFIG_PATH': str(cfg)}
        root = run_cli(['copy', 'root-file', '-d', ''], self.tmp, extra_env=env)
        self.assertEqual(root.returncode, 0, root.stderr)
        self.assertEqual(self.cloud.calls[-1][2], {'fileIds': ['root-file'], 'parentId': ''})
        before = len(self.cloud.calls)
        for args in [['rename', 'one', 'name', 'two'], ['rename', 'one', '../name'], ['copy', 'id']]:
            res = run_cli(args, self.tmp, extra_env=env)
            self.assertNotEqual(res.returncode, 0)
        self.assertEqual(before, len(self.cloud.calls))
