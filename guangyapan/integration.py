"""Generic download-job integration API for Guangyapan.

This module intentionally knows nothing about JavSP, scraping, presets or NFO.
It exposes a small token-protected job API for an external scheduler:

    POST /api/integration/jobs            create (or reuse) a download job
    GET  /api/integration/jobs            list jobs
    GET  /api/integration/jobs/{id}       job progress + verified file manifest
    POST /api/integration/jobs/{id}/retry retry a failed job
    POST /api/integration/jobs/{id}/cancel cancel a job
    GET  /api/integration/health          capability/version probe

All jobs are persisted atomically (0600). A background reconciler continues
cloud reconciliation, local queueing and on-disk verification after restarts.
"""

import hashlib
import hmac
import json
import os
import re
import secrets
import shutil
import threading
import time
import urllib.parse
import uuid

from .client import _atomic_write_json
from .downloader import fix_permissions

TOKEN_HASH_ITERATIONS = 120000
INCOMPLETE_DIR_NAME = ".guangyapan-incomplete"
_MAGNET_BTIH_RE = re.compile(r"urn:btih:([A-Za-z0-9]{32,40})", re.I)
_SAFE_NAME_RE = re.compile(r'[\x00-\x1f<>:"|?*]')

TERMINAL_STATUSES = ("local_done", "failed", "cancelled")


class IntegrationError(Exception):
    """Error carrying an HTTP status and a stable machine-readable code."""

    def __init__(self, message, status=400, code="bad_request"):
        super().__init__(message)
        self.message = str(message)
        self.status = int(status)
        self.code = code


def hash_token(token: str) -> str:
    """Return ``pbkdf2_sha256$<salt>$<hex>`` for an integration token."""
    token = str(token or "")
    salt = secrets.token_hex(16)
    dk = hashlib.pbkdf2_hmac(
        "sha256", token.encode("utf-8"), bytes.fromhex(salt), TOKEN_HASH_ITERATIONS
    ).hex()
    return f"pbkdf2_sha256${salt}${dk}"


def verify_token_hash(token: str, stored: str) -> bool:
    stored = str(stored or "").strip()
    if not stored or "$" not in stored:
        return False
    parts = stored.split("$")
    if len(parts) != 3 or parts[0] != "pbkdf2_sha256":
        return False
    salt_hex, expected_hex = parts[1], parts[2]
    try:
        actual = hashlib.pbkdf2_hmac(
            "sha256", str(token or "").encode("utf-8"), bytes.fromhex(salt_hex), TOKEN_HASH_ITERATIONS
        ).hex()
    except Exception:
        return False
    return hmac.compare_digest(actual, expected_hex)


def _as_int(value, default=0):
    try:
        if value is None or isinstance(value, bool):
            return default
        return int(value)
    except (TypeError, ValueError):
        return default


def _as_float(value, default=0.0):
    try:
        if value is None or isinstance(value, bool):
            return default
        return float(value)
    except (TypeError, ValueError):
        return default


class IntegrationManager:
    """Owns persistent integration jobs, token auth, path safety and reconcile."""

    def __init__(self, app, version: str = ""):
        self.app = app
        self.version = str(version or "")
        self._lock = threading.RLock()
        self._reconcile_lock = threading.RLock()
        self._stop = threading.Event()
        self._thread = None
        self.jobs = {}
        self.config_path = str(getattr(getattr(app, "client", None), "config_path", "") or "")
        self.config_dir = os.path.dirname(os.path.abspath(self.config_path)) if self.config_path else os.getcwd()
        self.reload_config()
        self._load_jobs()

    # ------------------------------------------------------------------
    # configuration / token
    # ------------------------------------------------------------------
    def reload_config(self):
        client = getattr(self.app, "client", None)
        cfg = {}
        if client is not None and isinstance(getattr(client, "config", None), dict):
            raw = client.config.get("integration")
            if isinstance(raw, dict):
                cfg = raw
        self._raw_config = dict(cfg)
        self.enabled = bool(cfg.get("enabled", False))
        self.token_hash = str(cfg.get("token_hash") or "").strip()
        roots = cfg.get("allowed_roots") or []
        if isinstance(roots, str):
            roots = [roots]
        cleaned = []
        if isinstance(roots, list):
            for root in roots:
                if isinstance(root, str) and root.strip():
                    value = os.path.abspath(root.strip()).replace("\\", "/")
                    if value not in cleaned:
                        cleaned.append(value)
        self.allowed_roots = cleaned
        self.stability_seconds = max(0.0, _as_float(cfg.get("stability_seconds", 15), 15.0))
        self.max_attempts = max(1, _as_int(cfg.get("max_attempts", 3), 3))
        self.reconcile_interval = max(1.0, _as_float(cfg.get("reconcile_interval_seconds", 5), 5.0))
        jobs_file = str(cfg.get("jobs_file") or "").strip()
        self.jobs_path = jobs_file if jobs_file else os.path.join(self.config_dir, "integration_jobs.json")
        self.env_token = str(os.environ.get("GUANGYAPAN_INTEGRATION_TOKEN", "") or "").strip()

    def verify_token(self, token: str) -> bool:
        token = str(token or "").strip()
        if not token:
            return False
        if self.token_hash:
            return verify_token_hash(token, self.token_hash)
        if self.env_token:
            return hmac.compare_digest(token.encode("utf-8"), self.env_token.encode("utf-8"))
        return False

    def health(self) -> dict:
        return {
            "enabled": bool(self.enabled),
            "version": self.version,
            "api": "guangyapan-download-integration/v1",
            "allowed_roots_count": len(self.allowed_roots),
        }

    # ------------------------------------------------------------------
    # persistence
    # ------------------------------------------------------------------
    def _load_jobs(self):
        jobs = {}
        try:
            with open(self.jobs_path, "r", encoding="utf-8") as handle:
                data = json.load(handle)
            raw = data.get("jobs") if isinstance(data, dict) else None
            if isinstance(raw, list):
                for item in raw:
                    if isinstance(item, dict) and item.get("job_id"):
                        jobs[str(item["job_id"])] = item
        except FileNotFoundError:
            pass
        except Exception as exc:
            self._log("WARN", f"读取联动作业存储失败，将以空存储启动: {exc}")
        self.jobs = jobs

    def _save_jobs(self):
        payload = {"version": 1, "updated_at": time.time(), "jobs": list(self.jobs.values())}
        try:
            _atomic_write_json(self.jobs_path, payload, mode=0o600)
        except Exception as exc:
            self._log("ERROR", f"写入联动作业存储失败: {exc}")

    # ------------------------------------------------------------------
    # helpers
    # ------------------------------------------------------------------
    def _log(self, level: str, message: str, details: str = None):
        logger = getattr(self.app, "log", None)
        if callable(logger):
            try:
                logger(level, "integration", message, details)
                return
            except Exception:
                pass

    @staticmethod
    def _real(path: str) -> str:
        return os.path.realpath(os.path.abspath(str(path))).replace("\\", "/")

    def _within(self, child: str, root: str) -> bool:
        c = self._real(child)
        r = self._real(root)
        return c == r or c.startswith(r.rstrip("/") + "/")

    @staticmethod
    def _base_name(name: str) -> str:
        return str(name or "").replace("\\", "/").split("/")[-1]

    def _sanitize_name(self, name: str) -> str:
        base = self._base_name(name)
        base = _SAFE_NAME_RE.sub("_", base).strip()
        base = base.strip(". ") or "unnamed"
        if base in (".", ".."):
            base = "unnamed"
        return base[:200]

    def _safe_join(self, base_dir: str, name: str) -> str:
        candidate = os.path.abspath(os.path.join(base_dir, name)).replace("\\", "/")
        if not self._within(candidate, base_dir):
            raise IntegrationError("目标路径越界", 403, "forbidden")
        return candidate

    def _validate_target_dir(self, raw):
        if not isinstance(raw, str) or not raw.strip():
            raise IntegrationError("target_dir 不能为空", 400, "bad_request")
        value = raw.strip()
        if "\x00" in value:
            raise IntegrationError("target_dir 非法", 400, "bad_request")
        normalized_parts = value.replace("\\", "/").split("/")
        if ".." in normalized_parts:
            raise IntegrationError("target_dir 不允许包含 ..", 403, "forbidden")
        if not os.path.isabs(value):
            raise IntegrationError("target_dir 必须是绝对路径", 400, "bad_request")
        if not self.allowed_roots:
            raise IntegrationError("光鸭联动未配置 allowed_roots", 403, "forbidden")
        real = self._real(value)
        for root in self.allowed_roots:
            if self._within(real, root):
                if INCOMPLETE_DIR_NAME in real.split("/"):
                    raise IntegrationError("target_dir 不能位于半成品隔离目录内", 403, "forbidden")
                return real, self._real(root)
        raise IntegrationError("target_dir 不在允许的下载根目录内", 403, "forbidden")

    def _parse_magnet(self, raw):
        if not isinstance(raw, str) or not raw.strip():
            raise IntegrationError("磁力链接不能为空", 400, "bad_request")
        magnet = raw.strip()
        if len(magnet) > 8192:
            raise IntegrationError("磁力链接过长", 400, "bad_request")
        if not magnet.lower().startswith("magnet:"):
            raise IntegrationError("仅支持磁力链接 (magnet:)", 400, "bad_request")
        match = _MAGNET_BTIH_RE.search(magnet)
        if not match:
            raise IntegrationError("磁力链接缺少有效的 btih", 400, "bad_request")
        return magnet, match.group(1).upper()

    @staticmethod
    def _normalize_selection(raw):
        out = {"file_indexes": [], "file_names": []}
        if raw in (None, {}):
            return out
        if not isinstance(raw, dict):
            raise IntegrationError("selection 格式无效", 400, "bad_request")
        indexes = raw.get("file_indexes") or []
        if not isinstance(indexes, list) or len(indexes) > 1000:
            raise IntegrationError("selection.file_indexes 必须是最多 1000 项的数组", 400, "bad_request")
        seen_idx = set()
        for item in indexes:
            if isinstance(item, bool) or not isinstance(item, int) or item < 0:
                raise IntegrationError("selection.file_indexes 必须是非负整数", 400, "bad_request")
            if item not in seen_idx:
                seen_idx.add(item)
                out["file_indexes"].append(item)
        names = raw.get("file_names") or []
        if not isinstance(names, list) or len(names) > 1000:
            raise IntegrationError("selection.file_names 必须是最多 1000 项的数组", 400, "bad_request")
        for item in names:
            if not isinstance(item, str) or not item.strip():
                raise IntegrationError("selection.file_names 必须是非空字符串", 400, "bad_request")
            base = item.strip().replace("\\", "/").split("/")[-1]
            if base and base not in out["file_names"]:
                out["file_names"].append(base)
        return out

    @staticmethod
    def _res_type(item) -> int:
        try:
            value = item.get("resType")
            if value is None:
                value = item.get("res_type")
            return 2 if int(value or 1) == 2 else 1
        except (TypeError, ValueError):
            return 1

    def _task_child_to_entry(self, item):
        if not isinstance(item, dict):
            return None
        fid = str(item.get("fileId") or item.get("file_id") or "").strip()
        fname = str(item.get("fileName") or item.get("name") or item.get("path") or "").strip()
        if not fid or not fname:
            return None
        size = _as_int(item.get("fileSize") if item.get("fileSize") is not None else item.get("size"), 0)
        return {"file_id": fid, "file_name": fname, "size": max(0, size), "res_type": self._res_type(item)}

    # ------------------------------------------------------------------
    # public view
    # ------------------------------------------------------------------
    def public_job(self, job: dict) -> dict:
        raw_files = job.get("files") or []
        files = []
        verified = 0
        for f in raw_files:
            state = str(f.get("state") or "pending")
            if state == "verified":
                verified += 1
            files.append({
                "file_id": str(f.get("file_id") or ""),
                "file_name": str(f.get("file_name") or ""),
                "size": _as_int(f.get("size"), 0),
                "path": f.get("path") if state == "verified" else None,
                "state": state,
                "verified_size": _as_int(f.get("verified_size"), 0),
            })
        total = len(files)
        status = str(job.get("status") or "cloud_pending")
        if status == "local_done":
            percent = 100
        elif total:
            percent = int(round(100.0 * verified / total))
        else:
            percent = 0
        if percent > 100:
            percent = 100
        return {
            "job_id": str(job.get("job_id") or ""),
            "idempotency_key": str(job.get("idempotency_key") or ""),
            "name": str(job.get("name") or ""),
            "status": status,
            "cloud_task_id": str(job.get("cloud_task_id") or ""),
            "target_dir": str(job.get("target_dir") or ""),
            "landing_dir": str(job.get("landing_dir") or ""),
            "attempts": _as_int(job.get("attempts"), 0),
            "last_error": str(job.get("last_error") or ""),
            "can_retry": bool(job.get("can_retry", False)),
            "created_at": _as_float(job.get("created_at"), 0.0),
            "updated_at": _as_float(job.get("updated_at"), 0.0),
            "quarantine_dir": str(job.get("quarantine_dir") or ""),
            "progress": {
                "completed_files": total if status == "local_done" else verified,
                "verified_files": verified,
                "total_files": total,
                "percent": percent,
            },
            "files": files,
        }

    # ------------------------------------------------------------------
    # job creation
    # ------------------------------------------------------------------
    def create_job(self, body: dict):
        body = body if isinstance(body, dict) else {}
        magnet, btih = self._parse_magnet(body.get("magnet"))
        selection = self._normalize_selection(body.get("selection"))
        target_dir, base_root = self._validate_target_dir(body.get("target_dir"))
        name = str(body.get("name") or "").strip()[:200]
        cloud_parent_id = str(body.get("cloud_parent_id") or "").strip()
        auto_download = body.get("auto_download", True)
        if not isinstance(auto_download, bool):
            auto_download = True
        idempotency_key = body.get("idempotency_key")
        if idempotency_key is not None:
            if not isinstance(idempotency_key, str) or not idempotency_key.strip() or len(idempotency_key) > 256:
                raise IntegrationError("idempotency_key 无效", 400, "bad_request")
            idempotency_key = idempotency_key.strip()
        else:
            basis = "|".join([
                btih,
                json.dumps(selection, sort_keys=True, separators=(",", ":")),
                target_dir,
            ])
            idempotency_key = hashlib.sha256(basis.encode("utf-8")).hexdigest()

        with self._lock:
            for existing in self.jobs.values():
                if existing.get("idempotency_key") == idempotency_key:
                    self._log("INFO", f"复用已有联动作业: {existing.get('job_id')}（幂等键命中）")
                    return 200, {"job": self.public_job(existing), "deduplicated": True}

        resolved = {}
        expected = []
        try:
            resolved = self.app.client.resolve_res(magnet) or {}
        except Exception as exc:
            raise IntegrationError(f"解析磁力链接失败: {exc}", 502, "upstream")
        bt_info, expected = self._expected_from_resolve(resolved, selection)

        file_indexes_for_cloud = list(selection["file_indexes"]) or None
        if not file_indexes_for_cloud and selection["file_names"]:
            derived = [e["file_index"] for e in expected if e.get("file_index") is not None]
            file_indexes_for_cloud = derived or None

        job_id = "gy-" + uuid.uuid4().hex[:16]
        landing_dir = self._safe_join(target_dir, job_id)
        if INCOMPLETE_DIR_NAME in landing_dir.split("/"):
            raise IntegrationError("落地目录非法", 403, "forbidden")
        now = time.time()
        job = {
            "job_id": job_id,
            "idempotency_key": idempotency_key,
            "name": name or str(bt_info.get("fileName") or bt_info.get("title") or "")[:200],
            "btih": btih,
            "magnet": magnet,
            "magnet_hash": hashlib.sha256(magnet.encode("utf-8")).hexdigest(),
            "selection": selection,
            "target_dir": target_dir,
            "base_dir": base_root,
            "landing_dir": landing_dir,
            "cloud_parent_id": cloud_parent_id,
            "cloud_task_id": "",
            "cloud_status": None,
            "cloud_done": False,
            "delivered_files": [],
            "expected_files": expected,
            "auto_download": auto_download,
            "status": "cloud_pending",
            "files": [],
            "attempts": 0,
            "last_error": "",
            "can_retry": False,
            "quarantine_dir": "",
            "created_at": now,
            "updated_at": now,
        }
        with self._lock:
            for existing in self.jobs.values():
                if existing.get("idempotency_key") == idempotency_key:
                    return 200, {"job": self.public_job(existing), "deduplicated": True}
            self.jobs[job_id] = job
            self._save_jobs()

        try:
            job["cloud_task_id"] = self._submit_cloud(
                job, selection, file_indexes_for_cloud, cloud_parent_id, job["name"]
            )
        except IntegrationError as exc:
            with self._lock:
                job["status"] = "failed"
                job["last_error"] = exc.message
                job["can_retry"] = True
                job["updated_at"] = time.time()
                self._save_jobs()
            raise

        with self._lock:
            job["updated_at"] = time.time()
            self._save_jobs()
        self._log("INFO", f"创建联动作业: {job_id}", f"云端任务ID: {job['cloud_task_id']} | 目标目录: {target_dir}")
        try:
            self.reconcile_job(job_id)
        except Exception:
            pass
        with self._lock:
            return 201, {"job": self.public_job(job), "deduplicated": False}

    def _expected_from_resolve(self, resolved, selection):
        bt_info = (resolved or {}).get("btResInfo") or {}
        if not isinstance(bt_info, dict):
            bt_info = {}
        subfiles = bt_info.get("subfiles")
        expected = []
        if isinstance(subfiles, list):
            for sf in subfiles:
                if not isinstance(sf, dict):
                    continue
                raw_name = str(sf.get("fileName") or sf.get("path") or "").strip()
                idx = sf.get("fileIndex")
                expected.append({
                    "file_index": idx if isinstance(idx, int) and not isinstance(idx, bool) else None,
                    "file_name": self._base_name(raw_name) if raw_name else "",
                    "size": max(0, _as_int(sf.get("fileSize") if sf.get("fileSize") is not None else sf.get("size"), 0)),
                })
        names = set(selection.get("file_names") or [])
        indexes = set(selection.get("file_indexes") or [])
        if names:
            selected = [e for e in expected if self._base_name(e["file_name"]) in names]
            if selected:
                expected = selected
        elif indexes:
            selected = [e for e in expected if e["file_index"] in indexes]
            if selected:
                expected = selected
        return bt_info, expected

    def _submit_cloud(self, job, selection, file_indexes, parent_id, new_name):
        try:
            res = self.app.client.cloud_add_magnet(
                job["magnet"],
                parent_id=parent_id or "",
                file_indexes=file_indexes,
                new_name=new_name or None,
            )
        except Exception as exc:
            raise IntegrationError(f"提交云端离线任务失败: {exc}", 502, "upstream")
        if not isinstance(res, dict):
            raise IntegrationError("云端离线任务返回格式无效", 502, "upstream")
        data = res.get("data") if isinstance(res.get("data"), dict) else {}
        task_id = str(data.get("taskId") or "").strip()
        if not task_id:
            message = res.get("msg") or res.get("message") or "未返回任务ID"
            raise IntegrationError(f"云端离线任务提交失败: {message}", 502, "upstream")
        return task_id

    # ------------------------------------------------------------------
    # reconcile: cloud
    # ------------------------------------------------------------------
    def _find_cloud_task(self, cloud_task_id: str):
        client = self.app.client
        page = 0
        seen = 0
        for _ in range(50):
            data = client.list_cloud_tasks(page=page, page_size=100) or {}
            if not isinstance(data, dict):
                break
            items = data.get("list")
            if not isinstance(items, list):
                items = data.get("items") if isinstance(data.get("items"), list) else []
            for item in items:
                if isinstance(item, dict) and str(item.get("taskId") or "") == str(cloud_task_id):
                    return item
            seen += len(items)
            total = _as_int(data.get("total"), 0)
            if not items or len(items) < 100 or (total and seen >= total):
                break
            page += 1
        return None

    @staticmethod
    def _cloud_state(task: dict) -> str:
        status = _as_int(task.get("status"), 0)
        file_id = str(task.get("fileId") or "").strip()
        err = task.get("errCode")
        err_text = "" if err is None else str(err).strip()
        if status == 3 or (err_text and err_text not in ("0", "None", "null")):
            return "failed"
        if status == 2 or file_id:
            return "done"
        if status == 4:
            return "paused"
        return "pending"

    def _list_cloud_children(self, parent_id: str):
        client = self.app.client
        if hasattr(client, "list_all_files"):
            items = client.list_all_files(parent_id=parent_id)
            return items if isinstance(items, list) else []
        items = []
        page = 0
        while page < 50:
            data = client.list_files(parent_id=parent_id, page=page, page_size=100) or {}
            batch = data.get("list") if isinstance(data, dict) else None
            if not isinstance(batch, list):
                break
            items.extend(batch)
            total = _as_int(data.get("total"), 0)
            if not batch or len(batch) < 100 or (total and len(items) >= total):
                break
            page += 1
        return items

    def _expand_folder_entry(self, entry: dict, depth: int = 0):
        out = []
        if depth >= 5:
            return out
        try:
            children = self._list_cloud_children(entry["file_id"])
        except Exception as exc:
            self._log("WARN", f"展开云端文件夹失败: {exc}")
            return out
        for child in children:
            ce = self._task_child_to_entry(child)
            if not ce:
                continue
            if ce["res_type"] == 2:
                out.extend(self._expand_folder_entry(ce, depth + 1))
            else:
                out.append(ce)
        return out

    def _collect_delivered(self, task: dict, job: dict):
        selection = job.get("selection") or {"file_indexes": [], "file_names": []}
        expected = job.get("expected_files") or []
        entries = []
        raw_list = None
        for key in ("files", "subfiles", "fileList"):
            value = task.get(key)
            if isinstance(value, list) and value:
                raw_list = value
                break
        if raw_list:
            for item in raw_list:
                entry = self._task_child_to_entry(item)
                if entry:
                    entries.append(entry)
        else:
            entry = self._task_child_to_entry(task)
            if entry:
                entries.append(entry)

        expanded = []
        for entry in entries:
            if entry["res_type"] == 2:
                expanded.extend(self._expand_folder_entry(entry))
            else:
                expanded.append(entry)

        # Multi-file resource where cloud only reports one opaque entry: probe
        # its children before deciding it is a single file.
        if len(expanded) == 1 and len(expected) > 1 and entries and entries[0]["res_type"] != 2:
            try:
                children = self._list_cloud_children(expanded[0]["file_id"])
            except Exception:
                children = []
            if children:
                probed = []
                for child in children:
                    ce = self._task_child_to_entry(child)
                    if not ce:
                        continue
                    if ce["res_type"] == 2:
                        probed.extend(self._expand_folder_entry(ce))
                    else:
                        probed.append(ce)
                if probed:
                    expanded = probed

        names = set(selection.get("file_names") or [])
        if names:
            matched = [e for e in expanded if self._base_name(e["file_name"]) in names]
            if matched:
                expanded = matched

        deduped = []
        seen = set()
        for entry in expanded:
            key = entry["file_id"]
            if key in seen:
                continue
            seen.add(key)
            deduped.append(entry)
        return deduped

    def _reconcile_cloud(self, job: dict):
        if job.get("cloud_done"):
            return
        cloud_task_id = str(job.get("cloud_task_id") or "").strip()
        if not cloud_task_id:
            return
        try:
            task = self._find_cloud_task(cloud_task_id)
        except Exception as exc:
            self._log("WARN", f"查询云端任务失败 ({job.get('job_id')}): {exc}")
            return
        if not task:
            return
        job["cloud_status"] = task.get("status")
        state = self._cloud_state(task)
        if state == "failed":
            detail = task.get("errMsg") or task.get("msg") or task.get("errCode") or "未知错误"
            self._fail_job(job, f"云端离线失败: {detail}")
            return
        if state != "done":
            return
        delivered = self._collect_delivered(task, job)
        if not delivered:
            self._fail_job(job, "云端离线完成但未返回可下载文件清单")
            return
        job["delivered_files"] = delivered
        job["cloud_done"] = True
        job["status"] = "cloud_done"
        job["updated_at"] = time.time()
        self._log("INFO", f"云端离线完成: {job.get('job_id')}", f"交付文件数: {len(delivered)}")

    # ------------------------------------------------------------------
    # reconcile: local downloads + verification
    # ------------------------------------------------------------------
    def _snapshot_downloads(self) -> dict:
        getter = getattr(self.app, "get_downloads_snapshot", None)
        if callable(getter):
            try:
                data = getter()
                return data if isinstance(data, dict) else {}
            except Exception:
                return {}
        downloads = getattr(self.app, "downloads", None)
        return downloads if isinstance(downloads, dict) else {}

    def _build_file_entries(self, job: dict):
        delivered = job.get("delivered_files") or []
        used = set()
        entries = []
        for item in delivered:
            base = self._sanitize_name(item.get("file_name") or "")
            candidate = base
            counter = 1
            while candidate.lower() in used:
                stem, ext = os.path.splitext(base)
                candidate = f"{stem} ({counter}){ext}"
                counter += 1
            used.add(candidate.lower())
            entries.append({
                "file_id": str(item.get("file_id") or ""),
                "file_name": str(item.get("file_name") or candidate),
                "safe_name": candidate,
                "size": max(0, _as_int(item.get("size"), 0)),
                "path": None,
                "state": "pending",
                "transfer_task_id": "",
                "requeues": 0,
                "verified_size": 0,
                "error": "",
            })
        return entries

    def _verify_file(self, f: dict, job: dict):
        """Return (ok, reason, kind, real_path, size)."""
        landing = str(job.get("landing_dir") or "")
        path = os.path.join(landing, str(f.get("safe_name") or ""))
        if not os.path.exists(path) and not os.path.islink(path):
            return False, "文件尚未落盘", "incomplete", None, 0
        if os.path.islink(path):
            return False, "文件为符号链接", "invalid", None, 0
        real = self._real(path)
        if not self._within(real, landing) or real == self._real(landing):
            return False, "文件路径越界", "invalid", None, 0
        if not os.path.isfile(real):
            return False, "不是常规文件", "invalid", None, 0
        if os.path.exists(real + ".aria2"):
            return False, "存在 .aria2 未完成标记", "incomplete", None, 0
        try:
            stat = os.stat(real)
        except OSError:
            return False, "无法读取文件状态", "incomplete", None, 0
        if stat.st_size <= 0:
            return False, "文件大小为 0", "invalid", None, 0
        expected = max(0, _as_int(f.get("size"), 0))
        if expected > 0 and stat.st_size != expected:
            return False, f"文件大小不一致 (期望 {expected}, 实际 {stat.st_size})", "incomplete", None, 0
        age = time.time() - stat.st_mtime
        if age < self.stability_seconds:
            return False, "文件仍在写入（稳定窗未到）", "pending", None, 0
        return True, "", "ok", real, stat.st_size

    def _maybe_enqueue(self, job: dict, f: dict):
        requeues = _as_int(f.get("requeues"), 0)
        if requeues >= self.max_attempts:
            f["state"] = "failed"
            f["error"] = "本地下载任务多次丢失"
            self._fail_job(job, "本地下载任务丢失且超过重试上限")
            return False
        landing = str(job.get("landing_dir") or "")
        if not landing:
            self._fail_job(job, "作业缺少落地目录")
            return False
        try:
            if os.path.islink(landing):
                self._fail_job(job, "落地目录不能是符号链接")
                return False
            os.makedirs(landing, exist_ok=True)
            fix_permissions(landing)
        except Exception as exc:
            self._fail_job(job, f"创建落地目录失败: {exc}")
            return False
        if not self._within(landing, job.get("base_dir") or job.get("target_dir") or landing):
            self._fail_job(job, "落地目录越界")
            return False
        name = str(f.get("safe_name") or "")
        try:
            task_id = self.app.start_download_task(
                f.get("file_id"), name, landing, file_size=max(0, _as_int(f.get("size"), 0))
            )
        except Exception as exc:
            self._fail_job(job, f"创建本地下载任务失败: {exc}")
            return False
        f["transfer_task_id"] = str(task_id or "")
        f["requeues"] = requeues + 1
        f["state"] = "downloading"
        f["path"] = None
        f["error"] = ""
        job["status"] = "downloading"
        job["updated_at"] = time.time()
        return True

    def _reconcile_local(self, job: dict):
        status = job.get("status")
        if status not in ("cloud_done", "downloading"):
            return
        if not job.get("delivered_files"):
            return
        if not job.get("auto_download", True):
            return
        files = job.get("files") or []
        if not files:
            files = self._build_file_entries(job)
            job["files"] = files
        snapshot = self._snapshot_downloads()
        for f in files:
            if f.get("state") == "verified":
                continue
            task_id = str(f.get("transfer_task_id") or "")
            task = snapshot.get(task_id) if task_id else None
            if task is None:
                ok, _reason, kind, real, size = self._verify_file(f, job)
                if ok:
                    f["state"] = "verified"
                    f["path"] = real
                    f["verified_size"] = size
                    f["error"] = ""
                    continue
                if kind == "invalid" and os.path.exists(os.path.join(job["landing_dir"], f.get("safe_name", ""))):
                    self._fail_job(job, f"本地文件校验失败: {_reason}")
                    return
                self._maybe_enqueue(job, f)
                if job.get("status") == "failed":
                    return
                continue
            task_status = str(task.get("status") or "")
            if task_status == "failed":
                f["state"] = "failed"
                f["error"] = str(task.get("error") or "下载失败")
                self._fail_job(job, f"本地下载失败: {f['error']}")
                return
            if task_status == "cancelled":
                f["state"] = "failed"
                self._fail_job(job, "本地下载已取消")
                return
            if task_status == "completed":
                ok, reason, kind, real, size = self._verify_file(f, job)
                if ok:
                    f["state"] = "verified"
                    f["path"] = real
                    f["verified_size"] = size
                    f["error"] = ""
                elif kind == "pending":
                    f["state"] = "downloading"
                else:
                    f["state"] = "failed"
                    f["error"] = reason
                    self._fail_job(job, f"本地文件校验失败: {reason}")
                    return
            else:
                f["state"] = "downloading"
        if files and all(f.get("state") == "verified" for f in files):
            job["status"] = "local_done"
            job["completed_at"] = time.time()
            job["last_error"] = ""
            job["can_retry"] = False
            job["updated_at"] = time.time()
            self._log("SUCCESS", f"联动作业本地完成: {job.get('job_id')}", f"文件数: {len(files)}")
        elif job.get("status") not in ("failed", "cancelled"):
            job["status"] = "downloading"
            job["updated_at"] = time.time()

    # ------------------------------------------------------------------
    # failure / quarantine
    # ------------------------------------------------------------------
    def _quarantine(self, job: dict):
        landing = str(job.get("landing_dir") or "")
        if not landing or not os.path.isdir(landing):
            return
        base = str(job.get("base_dir") or job.get("target_dir") or "")
        if not base:
            return
        dest_root = os.path.join(base, INCOMPLETE_DIR_NAME)
        dest = os.path.join(dest_root, f"{job.get('job_id')}-{int(time.time())}")
        try:
            os.makedirs(dest_root, exist_ok=True)
            if os.path.exists(dest):
                dest = dest + "-" + uuid.uuid4().hex[:4]
            shutil.move(landing, dest)
            job["quarantine_dir"] = dest.replace("\\", "/")
            for f in job.get("files") or []:
                if f.get("state") != "verified":
                    f["state"] = "quarantined"
                else:
                    # verified files were moved with the directory; they are not
                    # part of a completed manifest anymore.
                    f["state"] = "quarantined"
                f["path"] = None
        except Exception as exc:
            self._log("WARN", f"半成品隔离失败 ({job.get('job_id')}): {exc}")

    def _fail_job(self, job: dict, message: str):
        if job.get("status") in ("local_done", "cancelled"):
            return
        job["status"] = "failed"
        job["last_error"] = str(message)
        job["can_retry"] = True
        job["updated_at"] = time.time()
        self._quarantine(job)
        self._log("ERROR", f"联动作业失败: {job.get('job_id')} - {message}")

    # ------------------------------------------------------------------
    # reconcile entry points
    # ------------------------------------------------------------------
    def reconcile_job(self, job_id: str):
        with self._reconcile_lock:
            with self._lock:
                job = self.jobs.get(job_id)
                if job is None:
                    return None
                if job.get("status") in TERMINAL_STATUSES:
                    return job
            try:
                if job.get("status") in ("cloud_pending", "cloud_done", "downloading"):
                    self._reconcile_cloud(job)
                if job.get("status") in ("cloud_done", "downloading"):
                    self._reconcile_local(job)
            except Exception as exc:
                self._log("WARN", f"联动作业对账异常 ({job_id}): {exc}")
            with self._lock:
                job["updated_at"] = time.time()
                self._save_jobs()
            return job

    def reconcile_all(self):
        with self._lock:
            ids = [
                jid for jid, job in self.jobs.items()
                if job.get("status") not in TERMINAL_STATUSES
            ]
        for job_id in ids:
            try:
                self.reconcile_job(job_id)
            except Exception as exc:
                self._log("WARN", f"批量对账失败 ({job_id}): {exc}")

    def start(self):
        if not self.enabled:
            return
        if self._thread is not None and self._thread.is_alive():
            return
        self._stop.clear()

        def loop():
            try:
                self.reconcile_all()
            except Exception:
                pass
            while not self._stop.wait(self.reconcile_interval):
                try:
                    self.reconcile_all()
                except Exception:
                    pass

        self._thread = threading.Thread(target=loop, daemon=True)
        self._thread.start()

    def stop(self):
        self._stop.set()

    # ------------------------------------------------------------------
    # query / control
    # ------------------------------------------------------------------
    def get_job(self, job_id: str, reconcile: bool = True):
        job_id = str(job_id or "").strip()
        with self._lock:
            job = self.jobs.get(job_id)
        if job is None:
            raise IntegrationError("作业不存在", 404, "not_found")
        if reconcile and job.get("status") not in TERMINAL_STATUSES:
            self.reconcile_job(job_id)
        return job

    def list_jobs(self, status_filter: str = "", limit: int = 100):
        limit = max(1, min(500, _as_int(limit, 100)))
        with self._lock:
            jobs = list(self.jobs.values())
        if status_filter:
            jobs = [j for j in jobs if str(j.get("status") or "") == status_filter]
        jobs.sort(key=lambda j: _as_float(j.get("updated_at"), 0.0), reverse=True)
        return [self.public_job(j) for j in jobs[:limit]]

    def retry_job(self, job_id: str):
        job_id = str(job_id or "").strip()
        with self._reconcile_lock:
            with self._lock:
                job = self.jobs.get(job_id)
                if job is None:
                    raise IntegrationError("作业不存在", 404, "not_found")
                if job.get("status") != "failed":
                    raise IntegrationError("仅失败作业可重试", 409, "conflict")
                attempts = _as_int(job.get("attempts"), 0)
                if attempts >= self.max_attempts:
                    raise IntegrationError(f"已达到最大重试次数 ({self.max_attempts})", 409, "conflict")
                job["attempts"] = attempts + 1
                job["last_error"] = ""
                job["updated_at"] = time.time()
                cloud_done = bool(job.get("cloud_done"))
                if not cloud_done:
                    job["files"] = []
                    job["status"] = "cloud_pending"
                    job["can_retry"] = False
                    cloud_task_id = str(job.get("cloud_task_id") or "").strip()
                    try:
                        if cloud_task_id:
                            self.app.client.retry_cloud_task(cloud_task_id)
                        else:
                            selection = job.get("selection") or {"file_indexes": [], "file_names": []}
                            expected = job.get("expected_files") or []
                            indexes = list(selection.get("file_indexes") or []) or None
                            if not indexes and selection.get("file_names"):
                                derived = [e["file_index"] for e in expected if e.get("file_index") is not None]
                                indexes = derived or None
                            job["cloud_task_id"] = self._submit_cloud(
                                job, selection, indexes, job.get("cloud_parent_id", ""), job.get("name", "")
                            )
                    except IntegrationError as exc:
                        job["status"] = "failed"
                        job["last_error"] = exc.message
                        job["can_retry"] = True
                        self._save_jobs()
                        raise
                    except Exception as exc:
                        job["status"] = "failed"
                        job["last_error"] = f"云端重试失败: {exc}"
                        job["can_retry"] = True
                        self._save_jobs()
                        raise IntegrationError(job["last_error"], 502, "upstream")
                else:
                    job["files"] = []
                    job["quarantine_dir"] = ""
                    job["status"] = "cloud_done"
                    job["can_retry"] = False
                self._save_jobs()
        try:
            self.reconcile_job(job_id)
        except Exception:
            pass
        with self._lock:
            return 200, {"job": self.public_job(job)}

    def cancel_job(self, job_id: str):
        job_id = str(job_id or "").strip()
        with self._reconcile_lock:
            with self._lock:
                job = self.jobs.get(job_id)
                if job is None:
                    raise IntegrationError("作业不存在", 404, "not_found")
                if job.get("status") == "local_done":
                    raise IntegrationError("作业已完成，无法取消", 409, "conflict")
                if job.get("status") == "cancelled":
                    return 200, {"job": self.public_job(job)}
                snapshot = self._snapshot_downloads()
                for f in job.get("files") or []:
                    tid = str(f.get("transfer_task_id") or "")
                    if not tid:
                        continue
                    task = snapshot.get(tid)
                    if task is None:
                        continue
                    if str(task.get("status") or "") in ("completed", "failed", "cancelled"):
                        continue
                    try:
                        self.app.cancel_download_task(tid)
                    except Exception:
                        pass
                self._quarantine(job)
                job["status"] = "cancelled"
                job["last_error"] = ""
                job["can_retry"] = False
                job["updated_at"] = time.time()
                self._save_jobs()
        self._log("INFO", f"联动作业已取消: {job_id}")
        return 200, {"job": self.public_job(job)}

    # ------------------------------------------------------------------
    # HTTP dispatch
    # ------------------------------------------------------------------
    def dispatch(self, method: str, path: str, query: dict, body) -> tuple:
        self.reload_config()
        if not self.enabled:
            raise IntegrationError("联动接口未启用", 404, "disabled")
        if not isinstance(path, str) or not path.startswith("/api/integration"):
            raise IntegrationError("接口不存在", 404, "not_found")
        relative = path[len("/api/integration"):].rstrip("/") or "/"
        method = str(method or "GET").upper()
        query = query or {}
        if method == "GET" and relative == "/health":
            return 200, self.health()
        if method == "GET" and relative == "/jobs":
            status_filter = ""
            if isinstance(query.get("status"), list) and query["status"]:
                status_filter = str(query["status"][0] or "").strip()
            limit_raw = query.get("limit", ["100"])[0] if isinstance(query.get("limit"), list) else "100"
            return 200, {"jobs": self.list_jobs(status_filter=status_filter, limit=_as_int(limit_raw, 100))}
        if method == "POST" and relative == "/jobs":
            return self.create_job(body if isinstance(body, dict) else {})
        parts = [part for part in relative.split("/") if part]
        if len(parts) >= 2 and parts[0] == "jobs":
            job_id = urllib.parse.unquote(parts[1])
            if method == "GET" and len(parts) == 2:
                job = self.get_job(job_id, reconcile=True)
                return 200, {"job": self.public_job(job)}
            if method == "POST" and len(parts) == 3 and parts[2] == "retry":
                return self.retry_job(job_id)
            if method == "POST" and len(parts) == 3 and parts[2] == "cancel":
                return self.cancel_job(job_id)
        raise IntegrationError("接口不存在", 404, "not_found")