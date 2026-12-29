//! File operations shared by Web and CLI. Cloud Web paths: reference C.6/C.7;
//! rename/detail fields and task states: B.10. Never forward arbitrary envelopes.
use super::{CloudClient, CloudError, clean, code_zero};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use tokio::{sync::Mutex, time::Instant};

const MAX_ITEMS: usize = 50;
const BAD_INPUT: &str = "参数无效：请提供 1–50 个不重复的文件 ID 和完整参数";
const BAD_NAME: &str =
    "名称应为 1–255 个字符，不能包含路径、Windows 禁用字符、保留名或以空格、点结尾";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Action {
    Rename,
    Copy,
    Detail,
    CopyStatus,
}

impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rename => "重命名",
            Self::Copy => "提交复制",
            Self::Detail => "查看详情",
            Self::CopyStatus => "查询复制状态",
        }
    }

    fn path(self) -> &'static str {
        match self {
            Self::Rename => "/userres/v1/file/rename",
            Self::Copy => "/userres/v1/file/copy_file",
            Self::Detail => "/userres/v1/file/get_file_detail",
            Self::CopyStatus => "/userres/v1/get_task_status",
        }
    }

    // Pace concurrent batches as well as individual calls. No reservation is
    // left behind if the caller disconnects before acquiring the slot.
    async fn pace(self) {
        static SLOTS: [Mutex<Option<Instant>>; 4] = [const { Mutex::const_new(None) }; 4];
        let mut slot = SLOTS[self as usize].lock().await;
        if let Some(next) = *slot {
            tokio::time::sleep_until(next).await;
        }
        let ms = if self == Self::CopyStatus { 200 } else { 500 };
        *slot = Some(Instant::now() + Duration::from_millis(ms));
    }
}

fn valid_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let device = matches!(
        stem.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        stem.strip_prefix(prefix)
            .is_some_and(|suffix| suffix.chars().count() == 1 && "123456789¹²³".contains(suffix))
    });
    !device
        && !name.trim().is_empty()
        && name.encode_utf16().count() <= 255
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name.chars().any(char::is_control)
}

fn id(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| {
        !s.is_empty()
            && s.len() <= 256
            && !matches!(*s, "*" | "[redacted]")
            && !s
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || "/\\?&#".contains(c))
    })
}

pub(super) fn number(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.trim().parse().ok())
}

struct Request<'a> {
    key: &'a str,
    body: Value,
}

// Validate the entire batch before issuing even the first write. The Skill
// submits one source per copy, not a move-style 500-ID request.
fn prepare(action: Action, input: &Value) -> Result<Vec<Request<'_>>, &'static str> {
    let fields = input.as_object().ok_or(BAD_INPUT)?;
    let expected = match action {
        Action::Rename if !fields.contains_key("items") => 2,
        Action::Copy => 2,
        _ => 1,
    };
    if fields.len() != expected {
        return Err(BAD_INPUT);
    }
    let rows = match action {
        Action::Rename if fields.contains_key("items") => {
            input["items"].as_array().ok_or(BAD_INPUT)?.as_slice()
        }
        Action::Copy | Action::Detail if fields.contains_key("fileIds") => {
            input["fileIds"].as_array().ok_or(BAD_INPUT)?.as_slice()
        }
        _ => std::slice::from_ref(input),
    };
    if !(1..=MAX_ITEMS).contains(&rows.len()) {
        return Err(BAD_INPUT);
    }
    let mut seen = HashSet::new();
    let mut requests = Vec::new();
    for row in rows {
        let key = match action {
            Action::CopyStatus => id(&row["taskId"]),
            Action::Copy | Action::Detail if fields.contains_key("fileIds") => id(row),
            _ => id(&row["fileId"]),
        }
        .ok_or(BAD_INPUT)?;
        if !seen.insert(key) {
            return Err(BAD_INPUT);
        }
        let body = match action {
            Action::Rename => {
                if row.as_object().is_none_or(|obj| obj.len() != 2) {
                    return Err(BAD_INPUT);
                }
                let name = row["newName"]
                    .as_str()
                    .filter(|s| valid_name(s))
                    .ok_or(BAD_NAME)?;
                json!({"fileId":key,"newName":name})
            }
            Action::Copy => {
                let target = &input["targetParentId"];
                if target != "" && id(target).is_none() {
                    return Err("请指定目标目录 ID，根目录用空字符串");
                }
                if target == key {
                    return Err("不能复制到自身");
                }
                json!({"fileIds":[key],"parentId":target})
            }
            Action::Detail => json!({"fileId":key}),
            Action::CopyStatus => json!({"taskId":key}),
        };
        requests.push(Request { key, body });
    }
    Ok(requests)
}

fn failure(state: &str, code: &str, error: &str) -> Value {
    json!({"state": state, "code":code, "error":error})
}

// Skill C.6 requestWasRejected: a business error outside this list is
// not evidence that the write was never accepted. Never replay such a write.
fn write_rejected(n: u64) -> bool {
    matches!(n, 111..=116 | 119..=125 | 127 | 128 | 140..=144 | 146 | 150 | 153 | 154 | 157..=160 | 166 | 350..=354 | 430)
}

fn rejected(n: u64) -> Value {
    let (code, error) = match n {
        142 => ("REMOTE_DIRECTORY_NOT_FOUND", "目录不存在"),
        143 | 146 => ("REMOTE_FILE_NOT_FOUND", "文件不存在"),
        154 => ("REMOTE_TARGET_NOT_DIRECTORY", "目标不是目录"),
        160 => ("REMOTE_TARGET_CONFLICT", "目标同名冲突，请更换名称或目录"),
        _ => {
            let error = match n {
                110 | 117 | 118 => "登录已失效，请重新登录",
                111 | 123 => "权限不足，请检查账号或应用权限",
                112 => "云端拒绝参数，请检查名称与目录",
                127 | 429 => "请求过于频繁，请稍后再试",
                145 => "任务不存在，请核对目标目录",
                149 => "文件已删除",
                430 => "此操作需要有效会员",
                _ => "云端返回错误，请核对文件状态",
            };
            return failure("failed", &format!("REMOTE_API_ERROR_{n}"), error);
        }
    };
    failure("failed", code, error)
}

fn project(source: &Value, fields: &[&str]) -> Value {
    let mut result = json!({});
    for &key in fields {
        let v = &source[key];
        if v.is_number()
            || v.is_boolean()
            || v.as_str()
                .is_some_and(|s| s.len() <= 4096 && !s.contains("://"))
        {
            result[key] = v.clone();
        }
    }
    result
}

fn detail(data: &Value, key: &str) -> Option<Value> {
    let info = project(
        &data["fileInfo"],
        &[
            "fileId",
            "fileName",
            "fileSize",
            "bizId",
            "parentId",
            "depth",
            "mineType",
            "fileType",
            "resType",
            "ext",
            "fullParentIds",
            "ctime",
            "utime",
        ],
    );
    if info["fileId"] != key || info["fileName"].as_str().is_none_or(str::is_empty) {
        return None;
    }
    let mut result = json!({"state":"completed","fileInfo":info});
    if data["sizeInfo"].is_object() {
        result["sizeInfo"] = project(&data["sizeInfo"], &["size", "subDirCount", "subFileCount"]);
    }
    if let Some(videos) = data["videoResource"].as_array() {
        let mut variants = Vec::new();
        for video in videos.iter().take(32) {
            let source = &video["info"];
            if !source.is_object() {
                continue;
            }
            let mut info = project(
                source,
                &[
                    "duration",
                    "bitRate",
                    "frameRate",
                    "videoCodec",
                    "audioCodec",
                    "videoType",
                    "defaultResolution",
                    "resolutionName",
                    "source",
                ],
            );
            info["resolution"] = project(&source["resolution"], &["width", "height"]);
            variants.push(json!({"info":info}));
        }
        result["videoResource"] = Value::Array(variants);
    }
    Some(result)
}

fn decode(action: Action, key: &str, response: Result<Value, CloudError>) -> Value {
    let unknown = || {
        failure(
            "unknown",
            "RESULT_UNKNOWN",
            match action {
                Action::Rename | Action::Copy => "结果未确认，请检查目录，勿重复提交",
                Action::CopyStatus => "状态未确认，云端可能仍在执行，请稍后查询",
                Action::Detail => "无法获取详情或返回信息不完整",
            },
        )
    };
    let envelope = match response {
        Ok(v) if v.is_object() => v,
        Err(CloudError::Unauthorized | CloudError::Http(403)) => {
            return failure("failed", "ACCESS_DENIED", "登录失效或权限不足，请重新登录");
        }
        Err(CloudError::Http(429)) => return rejected(429),
        Err(CloudError::Http(status @ 400..=499)) if !matches!(status, 408 | 499) => {
            return failure(
                "failed",
                &format!("HTTP_{status}"),
                "云端拒绝请求，请检查参数与权限",
            );
        }
        _ => return unknown(),
    };
    if !code_zero(&envelope["code"]) {
        let Some(n) = number(&envelope["code"]) else {
            return unknown();
        };
        if matches!(action, Action::Rename | Action::Copy)
            && !write_rejected(n)
            && !matches!(n, 110 | 117 | 118 | 149 | 429)
        {
            let mut row = unknown();
            row["code"] = json!(format!("REMOTE_API_ERROR_{n}"));
            return row;
        }
        return rejected(n);
    }
    let data = &envelope["data"];
    match action {
        Action::Rename => json!({"state":"completed"}),
        Action::Detail => detail(data, key).unwrap_or_else(unknown),
        Action::Copy => match id(&data["taskId"]) {
            Some(task) => {
                json!({"state":"submitted","taskId":task,"createdFileId":null,"createdFileIdReported":false})
            }
            None => unknown(),
        },
        Action::CopyStatus => match number(&data["status"]) {
            Some(0) => json!({"state":"pending"}),
            Some(1) => json!({"state":"running"}),
            Some(2) => json!({"state":"completed"}),
            Some(3) => failure(
                "failed",
                "COPY_FAILED",
                "云端复制失败，请检查目标目录、同名冲突与权限",
            ),
            _ => unknown(),
        },
    }
}

impl CloudClient {
    pub async fn organize(&self, action: Action, input: &Value) -> Result<Value, &'static str> {
        let requests = prepare(action, input)?;
        let epoch = {
            let slot = self.session.lock().await;
            if slot.access.is_empty() && slot.refresh.is_empty() {
                return Err("请先登录光鸭网盘");
            }
            slot.epoch
        };
        let mut results = Vec::new();
        for request in requests {
            action.pace().await;
            let response = self
                .authorized_in_epoch(
                    action.path(),
                    "application/json",
                    request.body.to_string().into_bytes(),
                    Some(epoch),
                    true,
                )
                .await
                .map(|(v, session)| clean(v, &[&session.access, &session.refresh], false));
            let mut row = decode(action, request.key, response);
            if action == Action::CopyStatus
                && row.get("error").is_some()
                && row["code"] != "COPY_FAILED"
            {
                // Failure to read a task must not be reported as failure of the copy itself.
                row["state"] = json!("unknown");
            }
            if action == Action::Rename && row["state"] == "completed" {
                row["name"] = request.body["newName"].clone();
            }
            if action == Action::Copy {
                row["parentId"] = request.body["parentId"].clone();
                row["sourceFileId"] = json!(request.key);
            }
            row[if action == Action::CopyStatus {
                "taskId"
            } else {
                "fileId"
            }] = json!(request.key);
            results.push(row);
        }
        let success = results.iter().all(|r| r.get("error").is_none());
        Ok(json!({"success":success, "results":results}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_before_writing() {
        for name in [
            "", " ", "..", "a.", "a ", "a/b", "a\\b", "CON", "Lpt1.txt", "com²", "x:y", "x\n", "?",
            "|", "*",
        ] {
            assert!(!valid_name(name), "{name:?}");
        }
        assert!(valid_name(&"文".repeat(255)));
        assert!(!valid_name(&"文".repeat(256)));
        assert!(valid_name(".config"));
        for data in [
            json!({"fileIds":[]}),
            json!({"fileIds":["a","a"]}),
            json!({"fileIds":[1]}),
            json!({"fileId":"*"}),
            json!({"fileIds":(0..51).map(|n| n.to_string()).collect::<Vec<_>>()}),
        ] {
            assert!(prepare(Action::Detail, &data).is_err());
        }
    }

    #[test]
    fn strict_receipts_and_task_states() {
        for (status, state) in [
            (0, "pending"),
            (1, "running"),
            (2, "completed"),
            (3, "failed"),
            (4, "unknown"),
        ] {
            let v = decode(
                Action::CopyStatus,
                "job",
                Ok(json!({"code":null,"data":{"status":status.to_string()}})),
            );
            assert_eq!(v["state"], state);
        }
        for action in [Action::Copy, Action::CopyStatus, Action::Detail] {
            assert_eq!(decode(action, "id", Ok(json!({})))["state"], "unknown");
        }
        assert_eq!(
            decode(Action::Rename, "id", Err(CloudError::Transport))["state"],
            "unknown"
        );
        assert_eq!(
            decode(Action::Rename, "id", Ok(json!({"code":"0"})))["state"],
            "completed"
        );
        for code in [142, 143, 146, 154, 160, 430, 127, 111, 123, 149] {
            assert_eq!(
                decode(Action::Copy, "id", Ok(json!({"code":code})))["state"],
                "failed"
            );
        }
    }

    #[test]
    fn only_matching_projected_metadata() {
        let data = json!({"fileInfo":{"fileId":"v","fileName":"m","mineType":"video/mp4","thumbnail":"hidden"},
            "videoResource":[{"info":{"videoCodec":"h264","resolution":{"width":640,"raw":"hidden"},"url":"hidden"}}]});
        assert!(detail(&data, "other").is_none());
        let row = detail(&data, "v").unwrap();
        assert_eq!(row["videoResource"][0]["info"]["resolution"]["width"], 640);
        assert!(!row.to_string().contains("hidden"));
    }
}
