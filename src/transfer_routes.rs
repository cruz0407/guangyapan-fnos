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
        .route("/api/transfers/delete", post(control))
        .route("/api/transfers/clear-completed", post(control))
}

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
    let delete_file = body
        .get("deleteFile")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let result = match route.path() {
        "/api/batch-download-task" => {
            let Some(items) = body
                .get("items")
                .and_then(Value::as_array)
                .filter(|v| !v.is_empty())
            else {
                return error_json(StatusCode::BAD_REQUEST, "items 不能为空");
            };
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
                if id.trim().is_empty() || name.trim().is_empty() || !matches!(res_type, 1 | 2) {
                    return error_json(
                        StatusCode::BAD_REQUEST,
                        "仅支持带 fileId 和 fileName 的文件或文件夹",
                    );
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
            let policy = match body.get("conflictPolicy") {
                Some(v) => v.as_str().unwrap_or_default(),
                None => "overwrite",
            };
            match queue.batch_download(&entries, &dir, policy).await {
                Ok(v) => v,
                Err(e) => return error_json(StatusCode::BAD_REQUEST, e),
            }
        }
        "/api/transfers/cancel-all" => json!({"success":true,"cancelled":queue.cancel_all()}),
        "/api/transfers/clear-completed" => queue.remove(None, delete_file),
        path => {
            let Some(id) = body
                .get("taskId")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                return error_json(StatusCode::BAD_REQUEST, "taskId 不能为空");
            };
            match path {
                "/api/transfers/cancel" => json!({"success":queue.cancel(id)}),
                "/api/transfers/retry" => json!({"success":queue.retry(id)}),
                "/api/transfers/delete" => queue.remove(Some(id), delete_file),
                _ => return not_found().await,
            }
        }
    };
    json_response(StatusCode::OK, result, None)
}
