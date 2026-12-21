//! Test-only JSON bridge. Copy to src/main.rs in the isolated c7 crate.
use c7::download::{Options, run};
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

#[tokio::main(flavor = "current_thread")]
async fn main() {
    let r: Value = serde_json::from_reader(std::io::stdin()).unwrap();
    let url = r["url"].as_str().unwrap();
    assert!(url.starts_with("http://127.0.0.1:") || url.starts_with("https://127.0.0.1:"));
    let result = run(
        url,
        Path::new(r["output_path"].as_str().unwrap()),
        Options {
            expected: None,
            replace: true,
            resume_verified_prefix: r["resume"].as_bool().unwrap_or(false),
            rate_bps: r["rate_limit_bps"].as_u64(),
        },
        Default::default(),
        Duration::from_secs(40),
        |p| {
            println!(
                "{}",
                json!({"event":"progress","percent":p.percent,"downloaded":p.downloaded})
            )
        },
    )
    .await;
    println!(
        "{}",
        json!({"event":"result","ok":result.is_ok(),"error":result.err().map(|e|e.to_string())})
    );
}
