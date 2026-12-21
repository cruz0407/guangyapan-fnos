//! Test-only B9 public-entry adapter. Copy into examples/ in the disposable tree only.
use axum::{
    Json, Router,
    extract::{Query, State},
    http::StatusCode,
    routing::{get, post},
};
use guangyapan_hash::cloud::{CloudClient, CloudError};
use serde_json::{Value, json};
use std::{collections::HashMap, env, fs, path::PathBuf};

use guangyapan_hash::cloud::{
    UploadPlan,
    contracts::{StsGrant, StsPort},
};
use std::{
    path::Path,
    process::{Command, Stdio},
};
// Test bridge to the frozen judge's generated Python stub, not an OSS client.
// -I -S excludes PYTHONPATH/site packages. Allow only f616ca2's two stub texts.
const BRIDGE: &str = r#"
import hashlib, json, os, pathlib, sys, types
stub = pathlib.Path(os.environ['PYTHONPATH'].split(os.pathsep)[0]) / 'oss2.py'
source = stub.read_text(encoding='utf8')
if hashlib.sha256(source.encode()).hexdigest() not in {
 '87d9507c15bdc4ce3618c22d079a4b5dbb70eab46e39eef0beb2136410b65695',
 'f7446977981bccb859c6be628c08b5ba123d149979745a162526317a5e8566e6'}:
    sys.exit(2)
oss = types.ModuleType('oss2')
try: exec(source, oss.__dict__)
except ImportError: sys.exit(3)
ak, sk, token, endpoint, bucket, obj, path = json.load(sys.stdin.buffer)
auth = oss.StsAuth(ak, sk, token)
client = oss.Bucket(auth, endpoint, bucket, is_cname=True)
with open(path, 'rb') as f:
    client.put_object(obj, f, progress_callback=lambda n,t: print(f'[2/3] 上传中: {100*n//t}% ({n}/{t} bytes)'))
"#;
struct JudgeStub;
impl StsPort for JudgeStub {
    async fn upload(&self, g: StsGrant<'_>, path: &Path) -> Result<(), CloudError> {
        let mut child = Command::new("python")
            .args(["-I", "-S", "-X", "utf8", "-c", BRIDGE])
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| CloudError::Transport)?;
        let data = json!([
            g.access_key_id,
            g.secret_access_key,
            g.session_token,
            g.endpoint,
            g.bucket,
            g.object_path,
            path
        ]);
        serde_json::to_writer(child.stdin.take().unwrap(), &data)
            .map_err(|_| CloudError::Transport)?;
        match child.wait().map_err(|_| CloudError::Transport)?.code() {
            Some(0) => Ok(()),
            Some(3) => Err(CloudError::Api("检测到未安装阿里云 OSS SDK (oss2)".into())),
            _ => Err(CloudError::Transport),
        }
    }
}
async fn upload(c: &CloudClient, args: &[String]) -> Result<(), CloudError> {
    let path = Path::new(&args[2]);
    let option = |name: &str| {
        args.windows(2)
            .find(|p| p[0] == name)
            .map(|p| p[1].as_str())
    };
    let name = option("-n").unwrap_or_else(|| path.file_name().unwrap().to_str().unwrap());
    println!("⬆️ 开始上传: {name}");
    let hashes =
        guangyapan_hash::hash::calculate_all_hashes(path).map_err(|_| CloudError::Transport)?;
    println!("[1/3] 哈希计算完成 (GCID/CID)");
    let plan = c
        .prepare_upload(
            name,
            option("-d").unwrap_or_default(),
            hashes.file_size,
            &hashes.md5,
            &hashes.gcid,
            &hashes.cid,
        )
        .await?;
    let task = match plan {
        UploadPlan::Transfer(p) => p.transfer(&JudgeStub, path).await?,
        _ => return Err(CloudError::InvalidResponse),
    };
    println!("[3/3] 云端校验中...");
    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    let res = c.uploaded_file(&task).await?;
    if res["code"] != 0 || !res["data"]["fileId"].is_string() {
        return Err(CloudError::InvalidResponse);
    }
    println!("✅ 上传成功!");
    Ok(())
}
async fn files(
    State(c): State<CloudClient>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, String)> {
    c.list_files(q.get("parentId").map_or("", String::as_str), 0, 100, 3, 1)
        .await
        .map(Json)
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}
async fn login(State(c): State<CloudClient>, Json(input): Json<Value>) -> Json<Value> {
    Json(
        c.login_with_tokens(
            input["access_token"].as_str().unwrap_or_default(),
            input["refresh_token"].as_str().unwrap_or_default(),
        )
        .await
        .unwrap_or(json!({"status":"failed"})),
    )
}
async fn run() -> Result<(), CloudError> {
    let path = PathBuf::from(env::var_os("CONFIG_PATH").unwrap());
    let config: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let c = CloudClient::from_env(&config)?.with_persistence(move |patch| {
        let mut data: Value =
            serde_json::from_slice(&fs::read(&path).map_err(|_| CloudError::Persistence)?)
                .map_err(|_| CloudError::Persistence)?;
        data.as_object_mut()
            .unwrap()
            .extend(patch.as_object().unwrap().clone());
        let tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())
            .map_err(|_| CloudError::Persistence)?;
        serde_json::to_writer(tmp.as_file(), &data).map_err(|_| CloudError::Persistence)?;
        tmp.persist(&path).map_err(|_| CloudError::Persistence)?;
        Ok(())
    });
    let args: Vec<_> = env::args().collect();
    if args.get(1).is_some_and(|a| a == "upload") {
        return upload(&c, &args).await;
    }
    if args.get(1).is_some_and(|a| a == "list") {
        let data = c
            .list_files(args.get(2).map_or("", String::as_str), 0, 100, 3, 1)
            .await?;
        for file in data["list"].as_array().unwrap() {
            println!("{}", file["fileName"].as_str().unwrap_or_default());
        }
        return Ok(());
    }
    let app = Router::new()
        .route("/api/web-auth/status", get(|| async { Json(json!({})) }))
        .route("/api/files", get(files))
        .route("/api/auth/token-login", post(login))
        .route(
            "/api/user",
            get(|State(c): State<CloudClient>| async move { Json(c.get_user_profile().await) }),
        )
        .route(
            "/api/auth/logout",
            post(|State(c): State<CloudClient>| async move {
                c.logout()
                    .await
                    .map(|_| Json(json!({"code":0})))
                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
            }),
        )
        .with_state(c);
    let listener = tokio::net::TcpListener::bind((
        "127.0.0.1",
        env::var("PORT").unwrap().parse::<u16>().unwrap(),
    ))
    .await
    .unwrap();
    axum::serve(listener, app).await.unwrap();
    Ok(())
}
#[tokio::main]
async fn main() {
    if let Err(e) = run().await {
        eprintln!("{e}");
        std::process::exit(1)
    }
}
