#!/bin/sh
# Minimal POSIX entry point for the zero-dependency Rust FPK packager.
# Builds packaging/fpk-packager (offline; no external crates) and forwards args.
set -eu
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
repo_root=$(CDPATH='' cd -- "$script_dir/.." && pwd)
crate="$script_dir/fpk-packager"
rust_manifest="$script_dir/rust/manifest"

rust_manifest_version() {
    version=$(sed -n 's/^version="\([^"]*\)".*/\1/p' "$rust_manifest" | head -n 1)
    if [ -z "$version" ]; then
        echo "fpk-packager: error: missing rust profile version in $rust_manifest" >&2
        exit 2
    fi
    printf '%s' "$version"
}

# D47: packaging builds of the Rust server binary inject the independent Rust
# profile manifest version so runtime CLI/log/settings/version health all
# report the packaged version (for example 1.3.0-rust.1). Extra arguments are
# forwarded to cargo (for example --target or --offline).
if [ "${1:-}" = "build-rust" ]; then
    shift
    GYP_RUNTIME_VERSION=$(rust_manifest_version)
    export GYP_RUNTIME_VERSION
    echo "fpk-packager: GYP_RUNTIME_VERSION=$GYP_RUNTIME_VERSION" >&2
    cargo build --locked --release --manifest-path "$repo_root/Cargo.toml" \
        --bin guangyapan-rs "$@"
    exit $?
fi

cargo build --release --offline --manifest-path "$crate/Cargo.toml" >&2
bin="$crate/target/release/fpk-packager"
if [ ! -x "$bin" ] && [ -x "$bin.exe" ]; then
    bin="$bin.exe"
fi
exec "$bin" "$@"
