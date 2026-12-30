//! Child module of web; reuse its auth, body parsing and error envelope.
use super::*;
use crate::transfers::exec::BatchItem;
use axum::http::Uri;

pub(super) fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/batch-download-task", post(control))
        .route("/api/transfers/cancel", post(control))
        .route("/api/transfers/cancel-all", post(control))
        .route("/api/transfers/retry", post(control))
        .route("/api/transfers/pause", post(control))
        .route("/api/transfers/resume", post(control))
        .route("/api/transfers/pause-all", post(control))
        .route("/api/transfers/resume-all", post(control))
        .route("/api/transfers/delete", post(control))
        .route("/api/transfers/clear-completed", post(control))
}

/// D46/G-07/G-08: task control routes follow the legacy envelope semantics
/// (`a422a06:guangyapan/web_server.py:12728-12760`):
/// - `cancel` always answers `{"success": true}` and only cancels active tasks
///   (`pending`/`getting_url`/`downloading`);
/// - `retry` answers `{"success": <task exists and is retryable>}` (any
///   terminal task, including a previously completed one, can be retried);
/// - `pause`/`resume` (D58) are idempotent and answer `{"success": <changed>}`
///   for unknown/terminal ids and `true` for already-paused/already-active ones;
/// - `delete` removes any task by id, including active (pending/getting_url/
///   downloading) tasks after cancelling their worker, plus paused/terminal
///   tasks; `deleteFile` removes safe, receipt-verified completed deliveries or
///   managed half-products of failed/cancelled/active tasks (never an unrelated
///   target file);
/// - `clear-completed` clears `completed`, `failed` and `cancelled` and never
///   selects active tasks.
async fn control(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Query(query): Query<HashMap<String, String>>,
    route: Uri,
    bytes: Bytes,
) -> Response {
    if !is_authenticated(&state, &headers, Some(&query)) {
        return unauthorized_response();
    }
    let Some(body) = parse_body(&bytes) else {
        return error_json(StatusCode::BAD_REQUEST, "请求格式无效");
    };
    let queue = &state.transfers;
    // Legacy `bool(body.get("deleteFile", False))`; non-boolean JSON values stay
    // false (documented safe tightening, G-21).
    let delete_file = body
        .get("deleteFile")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let result = match route.path() {
        "/api/batch-download-task" => {
            // D46/G-03R: legacy `items=body.get("items") or []` is lenient:
            // an empty list answers 200 with zero counts and an invalid single
            // item is skipped silently instead of failing the whole batch.
            let empty = Vec::new();
            let items = body
                .get("items")
                .and_then(Value::as_array)
                .unwrap_or(&empty);
            let mut entries = Vec::with_capacity(items.len());
            for item in items {
                let id = value_to_text(&item["fileId"]);
                let name = value_to_text(&item["fileName"]);
                let res_type = match item.get("resType") {
                    None | Some(Value::Null) => 1,
                    Some(value) => match parse_int_value(value) {
                        Some(1) => 1,
                        Some(2) => 2,
                        _ => 0,
                    },
                };
                if res_type == 2 && (id.trim().is_empty() || name.trim().is_empty()) {
                    return error_json(StatusCode::BAD_REQUEST, "下载目录缺少标识或名称");
                }
                if id.trim().is_empty() || name.trim().is_empty() || !matches!(res_type, 1 | 2) {
                    continue;
                }
                entries.push(BatchItem {
                    file_id: id.trim().to_owned(),
                    file_name: name.trim().to_owned(),
                    res_type,
                    file_size: parse_int_value(&item["fileSize"]).unwrap_or(0),
                });
            }
            let dir = body
                .get("targetDir")
                .and_then(Value::as_str)
                .filter(|d| !d.is_empty())
                .map(str::to_owned)
                .unwrap_or_else(|| effective_download_dir(lock_config(&state).data()));
            // Legacy `_resolve_conflict_filename`: only "skip" and "rename" are
            // special, every other/unknown policy (or non-string) behaves as
            // "overwrite".
            let policy = match body.get("conflictPolicy").and_then(Value::as_str) {
                Some("skip") => "skip",
                Some("rename") => "rename",
                _ => "overwrite",
            };
            match queue.batch_download(&entries, &dir, policy).await {
                Ok(v) => v,
                Err(e) => return error_json(StatusCode::BAD_REQUEST, e),
            }
        }
        "/api/transfers/cancel-all" => json!({"success":true,"cancelled":queue.cancel_all()}),
        "/api/transfers/pause-all" => {
            json!({"success":true,"paused":queue.pause_all()})
        }
        "/api/transfers/resume-all" => {
            json!({"success":true,"resumed":queue.resume_all()})
        }
        "/api/transfers/clear-completed" => queue.remove(None, delete_file),
        path => {
            // Legacy `body.get("taskId", "")`: a missing id is an empty id,
            // never a 400.
            let id = body
                .get("taskId")
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_default();
            match path {
                "/api/transfers/cancel" => {
                    let cancelled = queue.cancel(&id);
                    if body.get("reportResult").and_then(Value::as_bool) == Some(true) {
                        json!({"success":cancelled,"cancelled":usize::from(cancelled)})
                    } else {
                        json!({"success":true})
                    }
                }
                "/api/transfers/retry" => json!({"success":queue.retry(&id)}),
                "/api/transfers/pause" => json!({"success":queue.pause(&id)}),
                "/api/transfers/resume" => json!({"success":queue.resume(&id)}),
                "/api/transfers/delete" => queue.remove(Some(&id), delete_file),
                _ => return not_found().await,
            }
        }
    };
    json_response(StatusCode::OK, result, None)
}
