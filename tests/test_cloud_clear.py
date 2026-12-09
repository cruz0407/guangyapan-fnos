import unittest

from guangyapan.web_server import GuangyapanApp


class FakeClient:
    def __init__(self, tasks, batch_ok=True):
        self.tasks = tasks
        self.batch_ok = batch_ok
        self.deleted = []
        self.batch_calls = 0

    def list_cloud_tasks(self, page=0, page_size=100):
        return {"list": self.tasks if page == 0 else [], "total": len(self.tasks)}

    def delete_cloud_tasks(self, ids, delete_file=False):
        self.batch_calls += 1
        if not self.batch_ok:
            return {"code": 400, "msg": "batch not supported"}
        self.deleted.extend(ids)
        return {"code": 0}

    def delete_cloud_task(self, tid, delete_file=False):
        self.deleted.append(tid)
        return {"code": 0}


def make_app(client):
    app = GuangyapanApp.__new__(GuangyapanApp)
    app.client = client
    app.log = lambda *a, **k: None
    return app


class ClearCloudRecordsTests(unittest.TestCase):
    def test_only_finished_and_failed_are_removed(self):
        client = FakeClient([
            {"taskId": "done", "status": 2},
            {"taskId": "hasfile", "status": 1, "fileId": "f1"},
            {"taskId": "failed", "status": 3},
            {"taskId": "running", "status": 1},
            {"taskId": "paused", "status": 4},
        ])
        res = make_app(client).clear_cloud_task_records()
        self.assertEqual(res["cleared"], 3)
        self.assertEqual(sorted(client.deleted), ["done", "failed", "hasfile"])

    def test_falls_back_to_single_delete_when_batch_rejected(self):
        client = FakeClient([{"taskId": "done", "status": 2}], batch_ok=False)
        res = make_app(client).clear_cloud_task_records()
        self.assertEqual(res["cleared"], 1)
        self.assertEqual(client.deleted, ["done"])
        self.assertEqual(client.batch_calls, 1)

    def test_empty_lists_report_zero(self):
        res = make_app(FakeClient([])).clear_cloud_task_records()
        self.assertEqual(res["cleared"], 0)
        self.assertEqual(res["failed"], 0)


if __name__ == "__main__":
    unittest.main()
