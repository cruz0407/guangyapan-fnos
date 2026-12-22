#!/usr/bin/env python3
"""Read-only route/frontend gap probe (D30 audit).

Compares:
  1. archived legacy `a422a06:guangyapan/web_server.py` do_GET/do_POST route table
  2. current Rust `src/**/*.rs` axum route table
  3. legacy embedded HTML fetch() targets (a422a06) vs current `assets/web/index.html`

No network, no writes to the repo except the optional --out evidence file.
Exit code 0 always (it is an audit probe, not a gate).
"""
from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

LEGACY_REF = "a422a06"
LEGACY_SERVER = "guangyapan/web_server.py"


def git_show(ref_path: str) -> str:
    out = subprocess.run(["git", "show", ref_path], capture_output=True, check=True)
    return out.stdout.decode("utf-8", "replace")


def _legacy_paths(section: str) -> set[str]:
    paths: set[str] = set()
    for m in re.finditer(r'path == "(/[^"]+)"', section):
        paths.add(m.group(1))
    for m in re.finditer(r'path in \(([^)]+)\)', section):
        for item in re.findall(r'"/[^"]+"', m.group(1)):
            paths.add(item.strip('"'))
    return paths


def legacy_routes(src: str) -> dict[str, set[str]]:
    def region(name: str, next_name: str) -> str:
        start = src.find(f"    def {name}(")
        if start < 0:
            return ""
        end = src.find(f"    def {next_name}(", start + 1)
        return src[start : end if end >= 0 else len(src)]

    get_src = region("do_GET", "do_POST")
    post_src = region("do_POST", "do_HEAD")
    head_src = region("do_HEAD", "do_OPTIONS")
    routes: dict[str, set[str]] = {
        "GET": _legacy_paths(get_src),
        "POST": _legacy_paths(post_src),
        "HEAD": _legacy_paths(head_src),
    }
    # do_GET dispatches /strm/* and /api/strm/stream explicitly; both dispatch integration
    for prefix in ("/strm/", "/api/strm/stream"):
        routes["GET"].add(prefix)
    for method in ("GET", "POST"):
        routes[method].add("/api/integration/")
    return routes


def rust_routes(src_dir: Path) -> dict[str, set[str]]:
    routes: dict[str, set[str]] = {"GET": set(), "POST": set(), "HEAD": set()}
    for path in sorted(src_dir.rglob("*.rs")):
        if path.name in {"b9_probe.rs", "probe.rs"} or path.name.endswith("_tests.rs"):
            continue
        text = path.read_text(encoding="utf-8", errors="replace")
        for m in re.finditer(r'\.route\(\s*"([^"]+)"', text):
            route = m.group(1)
            open_paren = text.find("(", m.start())
            depth = 0
            i = open_paren
            while i < len(text):
                if text[i] == "(":
                    depth += 1
                elif text[i] == ")":
                    depth -= 1
                    if depth == 0:
                        break
                i += 1
            segment = text[m.start() : i + 1]
            if re.search(r'(?<![A-Za-z0-9_])get\s*\(', segment):
                routes["GET"].add(route)
            if re.search(r'(?<![A-Za-z0-9_])post\s*\(', segment):
                routes["POST"].add(route)
            if re.search(r'(?<![A-Za-z0-9_])head\s*\(', segment):
                routes["HEAD"].add(route)
    return routes


def frontend_fetches(src: str) -> set[str]:
    out = set()
    for m in re.finditer(r'fetch\(\s*(["\'`])([^"\'`]+)\1', src):
        raw = m.group(2)
        if not raw.startswith("/api/"):
            continue
        raw = raw.split("${")[0]
        out.add(raw.split("?")[0].rstrip("/"))
    for m in re.finditer(r'xhr\.open\(\s*"(?:GET|POST)"\s*,\s*"(/api/[^"]+)"', src):
        out.add(m.group(1).split("?")[0].rstrip("/"))
    return out


def normalize(path: str) -> str:
    if path.startswith("/strm/"):
        return "/strm/*"
    if path.startswith("/api/strm/stream"):
        return "/api/strm/stream"
    if path.startswith("/api/integration/"):
        return "/api/integration/*"
    return re.sub(r"\{[^}]+\}", "*", path)


def summarize(method_routes: dict[str, set[str]]) -> dict[str, list[str]]:
    return {k: sorted({normalize(p) for p in v}) for k, v in method_routes.items()}


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", help="write JSON report to this path instead of stdout")
    args = ap.parse_args()

    root = Path(__file__).resolve().parents[2]
    legacy_src = git_show(f"{LEGACY_REF}:{LEGACY_SERVER}")
    legacy = summarize(legacy_routes(legacy_src))
    rust = summarize(rust_routes(root / "src"))

    legacy_ui = sorted(frontend_fetches(legacy_src))
    rust_ui_src = (root / "assets/web/index.html").read_text(encoding="utf-8", errors="replace")
    rust_ui = sorted(frontend_fetches(rust_ui_src))

    legacy_all = {p for m in legacy for p in legacy[m]}
    rust_all = {p for m in rust for p in rust[m]}

    report = {
        "baseline": {"legacy_ref": LEGACY_REF, "legacy_server": LEGACY_SERVER},
        "legacy_routes": legacy,
        "rust_routes": rust,
        "legacy_routes_missing_in_rust": {
            m: sorted(set(legacy[m]) - set(rust[m])) for m in ("GET", "POST")
        },
        "rust_routes_missing_in_legacy": {
            m: sorted(set(rust[m]) - set(legacy[m])) for m in ("GET", "POST")
        },
        "frontend": {
            "legacy_ui_fetches": legacy_ui,
            "rust_ui_fetches": rust_ui,
            "legacy_ui_only": sorted(set(legacy_ui) - set(rust_ui)),
            "rust_ui_only": sorted(set(rust_ui) - set(legacy_ui)),
            "rust_ui_fetches_without_rust_route": sorted(
                p for p in rust_ui if p not in rust_all
            ),
            "legacy_ui_fetches_without_legacy_route": sorted(
                p for p in legacy_ui if p not in legacy_all
            ),
        },
        "counts": {
            "legacy_get": len(legacy["GET"]),
            "legacy_post": len(legacy["POST"]),
            "legacy_head": len(legacy["HEAD"]),
            "rust_get": len(rust["GET"]),
            "rust_post": len(rust["POST"]),
            "rust_head": len(rust["HEAD"]),
            "rust_ui_fetches": len(rust_ui),
            "legacy_ui_fetches": len(legacy_ui),
        },
    }
    payload = json.dumps(report, ensure_ascii=False, indent=2)
    if args.out:
        target = Path(args.out)
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_text(payload + "\n", encoding="utf-8")
    else:
        print(payload)
    return 0


if __name__ == "__main__":
    sys.exit(main())

