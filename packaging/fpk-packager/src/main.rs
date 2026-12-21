//! `fpk-packager` command line entry.
//!
//! Zero external crates (standard library only) so it can be built offline in
//! any release environment without a Python runtime.

mod gzip;
mod json;
mod packager;
mod tar;

use std::env;
use std::fs;
use std::path::PathBuf;

use packager::{Arch, BuildRequest, Profile};

fn main() {
    if let Err(err) = run() {
        eprintln!("fpk-packager: error: {err}");
        std::process::exit(2);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        None | Some("-h") | Some("--help") | Some("help") => {
            print_usage();
            Ok(())
        }
        Some("version") | Some("--version") => {
            println!("fpk-packager {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("build") => run_build(&args[1..]),
        Some(other) => Err(format!("unknown command '{other}' (use --help for usage)")),
    }
}

fn print_usage() {
    println!(
        "fpk-packager {}\n\n\
Usage:\n  \
fpk-packager build --repo <dir> --profile <legacy-python|rust> [options]\n  \
fpk-packager version\n\n\
Options for build:\n  \
--repo <dir>          Repository root (manifest, cmd/, config/, ui/, icon.png, ...)\n  \
--profile <name>      legacy-python (parity baseline) or rust (Rust artifact payload)\n  \
--arch <arch>         x86_64, arm, or all (default: all)\n  \
--out-dir <dir>       Output directory (default: --repo)\n  \
--app-tgz-out <file>  Also write the inner app.tgz to this path\n  \
--work-dir <dir>      Keep app.tgz + manifest intermediates in this directory\n  \
--binary <path>       rust profile only: path to the built guangyapan-rs artifact\n  \
--scripts <dir>       rust profile: lifecycle cmd/ directory (default: <repo>/packaging/rust/cmd)\n  \
--config-dir <dir>    Override config/ directory (default: <repo>/config)",
        env!("CARGO_PKG_VERSION")
    );
}

fn run_build(args: &[String]) -> Result<(), String> {
    let mut repo: Option<PathBuf> = None;
    let mut arch_arg = String::from("all");
    let mut profile_arg: Option<String> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut app_tgz_out: Option<PathBuf> = None;
    let mut work_dir: Option<PathBuf> = None;
    let mut binary: Option<PathBuf> = None;
    let mut scripts_dir: Option<PathBuf> = None;
    let mut config_dir: Option<PathBuf> = None;

    let mut index = 0;
    while index < args.len() {
        let flag = args[index].as_str();
        let value = args
            .get(index + 1)
            .ok_or_else(|| format!("option {flag} requires a value"))?
            .clone();
        match flag {
            "--repo" => repo = Some(PathBuf::from(value)),
            "--arch" => arch_arg = value,
            "--profile" => profile_arg = Some(value),
            "--out-dir" => out_dir = Some(PathBuf::from(value)),
            "--app-tgz-out" => app_tgz_out = Some(PathBuf::from(value)),
            "--work-dir" => work_dir = Some(PathBuf::from(value)),
            "--binary" => binary = Some(PathBuf::from(value)),
            "--scripts" => scripts_dir = Some(PathBuf::from(value)),
            "--config-dir" => config_dir = Some(PathBuf::from(value)),
            other => return Err(format!("unknown option '{other}'")),
        }
        index += 2;
    }

    let repo = repo.ok_or_else(|| "build requires --repo <dir>".to_string())?;
    let profile = Profile::parse(
        profile_arg
            .as_deref()
            .ok_or_else(|| "build requires --profile <legacy-python|rust>".to_string())?,
    )?;
    let arches = match arch_arg.as_str() {
        "all" => vec![Arch::X86_64, Arch::Arm],
        other => vec![Arch::parse(other)?],
    };
    let out_dir = out_dir.unwrap_or_else(|| repo.clone());

    for arch in arches {
        let request = BuildRequest {
            repo: repo.clone(),
            arch,
            profile,
            out_dir: out_dir.clone(),
            app_tgz_out: app_tgz_out.clone(),
            work_dir: work_dir.clone(),
            binary: binary.clone(),
            scripts_dir: scripts_dir.clone(),
            config_dir: config_dir.clone(),
        };
        let result = packager::build(&request)?;
        let fpk_size = fs::metadata(&result.fpk_path)
            .map(|meta| meta.len())
            .unwrap_or(0);
        println!(
            "fpk-packager: profile={} arch={} version={} payload_entries={} outer_entries={} app_tgz_bytes={} fpk_bytes={} -> {}",
            profile.as_str(),
            arch.tag(),
            result.version,
            result.payload_entries,
            result.outer_entries,
            result.app_tgz_bytes.len(),
            fpk_size,
            result.fpk_path.display()
        );
    }
    Ok(())
}
