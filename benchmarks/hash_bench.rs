//! D23 benchmark helper for the Rust hash kernel.
//!
//! Uses only the public `guangyapan_hash` library API; it does not change any
//! production code or semantics. Build it against the release rlib:
//!
//!   cargo build --locked --release --lib
//!   rustc --edition 2024 -O benchmarks/hash_bench.rs \
//!     --extern guangyapan_hash=target/release/libguangyapan_hash.rlib \
//!     -L dependency=target/release/deps \
//!     -o target/release/hash_bench
//!
//! Output is one JSON object on stdout with per-iteration wall times and the
//! hashes returned by the kernel, so the Python runner can compare it with the
//! sealed legacy `guangyapan/hash_utils.py` (a422a06).

use std::env;
use std::io;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::Instant;

use guangyapan_hash::{
    AllHashes, GcidCid, calculate_all_hashes, calculate_file_md5, calculate_gcid_cid,
};

enum Outcome {
    All(AllHashes),
    GcidCid(GcidCid),
    Md5(String),
}

fn usage() -> ! {
    eprintln!(
        "usage: hash_bench --op <all|gcid_cid|md5> --path <file> [--repeats N] [--warmup N]"
    );
    exit(2);
}

fn run_op(op: &str, path: &Path) -> io::Result<Outcome> {
    match op {
        "all" => calculate_all_hashes(path).map(Outcome::All),
        "gcid_cid" => calculate_gcid_cid(path).map(Outcome::GcidCid),
        "md5" => calculate_file_md5(path).map(Outcome::Md5),
        other => {
            eprintln!("unknown op: {other}");
            exit(2);
        }
    }
}

fn outcome_json(outcome: &Outcome) -> String {
    match outcome {
        Outcome::All(h) => format!(
            "{{\"md5\":\"{}\",\"gcid\":\"{}\",\"cid\":\"{}\",\"fileSize\":{}}}",
            h.md5, h.gcid, h.cid, h.file_size
        ),
        Outcome::GcidCid(h) => format!(
            "{{\"gcid\":\"{}\",\"cid\":\"{}\",\"fileSize\":{}}}",
            h.gcid, h.cid, h.file_size
        ),
        Outcome::Md5(md5) => format!("{{\"md5\":\"{md5}\"}}"),
    }
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let mut op = String::new();
    let mut path: Option<PathBuf> = None;
    let mut repeats: usize = 5;
    let mut warmup: usize = 1;

    let mut i = 0;
    while i < args.len() {
        let key = args[i].as_str();
        match key {
            "--op" | "--path" | "--repeats" | "--warmup" => {
                i += 1;
                if i >= args.len() {
                    usage();
                }
                let value = &args[i];
                match key {
                    "--op" => op = value.clone(),
                    "--path" => path = Some(PathBuf::from(value)),
                    "--repeats" => {
                        repeats = value.parse().unwrap_or_else(|_| usage());
                    }
                    "--warmup" => {
                        warmup = value.parse().unwrap_or_else(|_| usage());
                    }
                    _ => unreachable!(),
                }
            }
            other => {
                eprintln!("unknown argument: {other}");
                usage();
            }
        }
        i += 1;
    }

    if op.is_empty() {
        eprintln!("--op is required");
        usage();
    }
    let path = path.unwrap_or_else(|| {
        eprintln!("--path is required");
        usage();
    });
    if repeats == 0 {
        eprintln!("--repeats must be >= 1");
        usage();
    }
    if !matches!(op.as_str(), "all" | "gcid_cid" | "md5") {
        eprintln!("unknown op: {op}");
        usage();
    }

    let mut last_outcome: Option<Outcome> = None;
    for _ in 0..warmup {
        match run_op(&op, &path) {
            Ok(outcome) => last_outcome = Some(outcome),
            Err(err) => {
                eprintln!("hash error: {err}");
                exit(3);
            }
        }
    }

    let mut samples: Vec<f64> = Vec::with_capacity(repeats);
    for _ in 0..repeats {
        let started = Instant::now();
        let outcome = match run_op(&op, &path) {
            Ok(outcome) => outcome,
            Err(err) => {
                eprintln!("hash error: {err}");
                exit(3);
            }
        };
        samples.push(started.elapsed().as_secs_f64());
        last_outcome = Some(outcome);
    }

    let outcome = last_outcome.expect("repeats >= 1");
    let sample_text = samples
        .iter()
        .map(|value| format!("{value:?}"))
        .collect::<Vec<_>>()
        .join(",");
    println!(
        "{{\"op\":\"{}\",\"repeats\":{},\"warmup\":{},\"samples_seconds\":[{}],\"result\":{}}}",
        op,
        repeats,
        warmup,
        sample_text,
        outcome_json(&outcome)
    );
}
