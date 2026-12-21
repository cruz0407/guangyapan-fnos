"""Run the standalone Rust probe against unmodified B6/B8 fake clouds only."""
import importlib
import os
import subprocess
import sys
from pathlib import Path

root = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(root))
fixture = importlib.import_module('tests.cli_parity.fake_cloud_cli')


def run(exe, mode, cloud, ca=None):
    env = {**os.environ, **fixture.cloud_env(cloud)}
    if ca:
        env['SSL_CERT_FILE'] = ca
    result = subprocess.run([exe, mode], env=env, capture_output=True, timeout=45)
    # Never echo child output: it might contain sensitive data on a regression.
    assert result.returncode == 0, (mode, result.returncode)
    assert not result.stdout and not result.stderr, mode


def account_checks(exe):
    auth = importlib.import_module('tests.cloud_parity.fake_cloud').AuthFakeCloud()
    try:
        auth.accept_tokens = {auth.new_access_token}
        auth.refresh_delay = 0.15
        run(exe, 'parallel-401', auth)
        assert len(auth.refresh_requests) == 1
        lists = auth.requests_for('/get_file_list')
        assert sum(call['status'] == 200 for call in lists) == 5
        assert 1 <= sum(call['status'] == 401 for call in lists) <= 5
        auth.accept_tokens = {'candidate-only', 'synthetic-access-only'}
        run(exe, 'rollback', auth)
        profiles = auth.requests_for('/v1/user/me')
        assert len(profiles) == 2
        assert profiles[-1]['authorization'] == 'Bearer synthetic-access-only'
        print('Concurrent 401 rotation and persistence failure rollback passed')
    finally:
        auth.stop()


def main(exe):
    account_checks(exe)
    cloud = fixture.CliFakeCloud()
    other = fixture.CliFakeCloud()
    try:
        cloud.folders = {'parent': [{'fileId': 'f1', 'fileName': 'movie.mp4'}]}
        cloud.tasks = [{'taskId': 'existing'}]
        run(exe, 'wrong-ca', cloud, other.ca_file)
        assert not cloud.snapshot()
        run(exe, 'happy', cloud)
        calls = cloud.snapshot()
        assert all(item['connect'] == 'api.guangyapan.com:443' for item in calls)
        assert [item['path'].rsplit('/', 1)[-1] for item in calls] == [
            'get_file_list', 'list_task', 'get_res_download_url', 'create_dir',
            'resolve_res', 'create_task', 'resolve_torrent', 'create_task',
            'get_res_center_token', 'check_can_flash_upload', 'get_info_by_task_id']
        bodies = [item['body'] for item in calls]
        assert bodies[0] == {'parentId':'parent', 'page':0, 'pageSize':100, 'orderBy':3, 'sortType':1}
        assert bodies[1] == {'page':0, 'pageSize':20, 'type':0}
        assert bodies[2] == {'fileId': 'f1'}
        assert bodies[3] == {'name':'NewFolder', 'dirName':'NewFolder', 'parentId':'parent'}
        assert bodies[5]['newName'] == 'Renamed' and bodies[5]['parentId'] == 'p1'
        assert 'name="torrent"' in bodies[6] and 'pack.torrent' in bodies[6]
        assert bodies[7]['newName'] == 'Pack' and bodies[7]['parentId'] == 'p2'
        assert bodies[8] == {'capacity':30, 'name':'Uploaded.txt', 'parentId':'p3',
                             'res':{'fileSize':11, 'md5':'synthetic-md5'}}
        assert bodies[9] == {'taskId':'ut-1', 'gcid':'synthetic-gcid', 'cid':'synthetic-cid'}
        assert bodies[10] == {'taskId':'ut-1'}
        cloud.file_list_error = 'mock list failure'
        cloud.list_error = 'synthetic-access-only'
        cloud.download_no_url = True
        cloud.create_error = 'quota exceeded'
        cloud.create_dir_response = {'code': 400, 'msg': 'already exists'}
        run(exe, 'errors', cloud)
        assert len(cloud.snapshot()) == 16
        print('B6/B8 local TLS probe: 11 success calls, 5 error calls, wrong CA rejected')
    finally:
        cloud.stop()
        other.stop()


if __name__ == '__main__':
    main(str(Path(sys.argv[1]).resolve()))
