//! Standalone example for the isolated TLS probe, not a CLI entry point.
use guangyapan_hash::cloud::{CloudClient, CloudError};
use serde_json::json;

#[tokio::main]
async fn main() -> Result<(), CloudError> {
    let client = CloudClient::from_env(&json!({
        "access_token":"synthetic-access-only", "refresh_token":"synthetic-refresh-only", "expires_at":4_102_444_800_u64
    }))?;
    match std::env::args().nth(1).as_deref() {
        Some("parallel-401") => {
            let mut calls = tokio::task::JoinSet::new();
            for _ in 0..5 {
                let clone = client.clone();
                calls.spawn(async move { clone.list_files("parent", 0, 100, 3, 1).await });
            }
            while let Some(call) = calls.join_next().await {
                assert!(call.unwrap().is_ok());
            }
            assert_eq!(client.session_version().await.0, 1);
        }
        Some("rollback") => {
            let client = client.with_persistence(|_| Err(CloudError::Persistence));
            assert!(matches!(
                client.login_with_tokens("candidate-only", "").await,
                Err(CloudError::Persistence)
            ));
            assert_eq!(client.session_version().await.0, 0);
            assert_eq!(client.get_user_profile().await["is_logged_in"], true);
        }
        Some("happy") => {
            let files = client.list_files("parent", 0, 100, 3, 1).await?;
            assert_eq!(files["list"][0]["fileId"], "f1");
            let tasks = client.clone().list_cloud_tasks(0, 20, 0).await?;
            assert_eq!(tasks["list"][0]["taskId"], "existing");
            let link = client.get_download_url("f1").await?;
            assert!(
                link["signedURL"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("http://127.0.0.1:"))
            );
            let folder = client.create_folder("  NewFolder  ", "parent").await?;
            assert_eq!(folder["data"]["fileId"], "dir-1");
            let url = "magnet:?xt=urn:btih:0123456789ABCDEF0123456789ABCDEF01234567";
            let resolved = client.resolve_res(url).await?;
            assert!(resolved["btResInfo"]["subfiles"].is_array());
            let magnet = client
                .cloud_add_magnet(url, "p1", None, Some("Renamed"))
                .await?;
            assert!(magnet["data"]["taskId"].is_string());
            let torrent = client
                .cloud_add_torrent(b"d4:infod4:name4:Packee", "pack.torrent", "p2", None, None)
                .await?;
            assert!(torrent["data"]["taskId"].is_string());
            let upload = client
                .upload_token("Uploaded.txt", "p3", 11, "synthetic-md5")
                .await?;
            let task = upload["data"]["taskId"]
                .as_str()
                .expect("missing upload task");
            assert_eq!(
                client
                    .check_flash(task, "synthetic-gcid", "synthetic-cid")
                    .await?["data"]["canFlashUpload"],
                true
            );
            assert_eq!(client.uploaded_file(task).await?["data"]["fileId"], "uf-1");
        }
        Some("errors") => {
            let err = client.list_files("", 0, 100, 3, 1).await.unwrap_err();
            assert!(err.to_string().contains("mock list failure"));
            let err = client.list_cloud_tasks(0, 20, 0).await.unwrap_err();
            assert!(!format!("{err:?} {err}").contains("synthetic"));
            assert_eq!(client.get_download_url("f1").await?, json!({}));
            let result = client
                .cloud_add_magnet("magnet:?xt=urn:btih:fixture", "", None, None)
                .await?;
            assert_eq!(result["msg"], "quota exceeded");
            let result = client.create_folder("NewFolder", "").await?;
            assert_eq!(result["code"], 400);
        }
        Some("wrong-ca") => {
            assert!(matches!(
                client.list_files("", 0, 100, 3, 1).await,
                Err(CloudError::Transport)
            ));
        }
        _ => panic!("expected fixture case"),
    }
    Ok(())
}
