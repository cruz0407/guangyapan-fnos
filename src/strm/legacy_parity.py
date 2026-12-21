#!/usr/bin/env python3
"""Isolated parity harness: legacy a422a06 `web_server.py` vs `src/strm`.

The script never touches the app, cloud APIs or the NAS. It extracts the
sealed legacy helpers and `start_strm_sync_task` from git history, runs them
against fake clients in a private temporary directory, copies `mod.rs` /
`tests.rs` into a throw-away zero-dependency crate, and compares both sides.

Usage (from the repository root):
    python src/strm/legacy_parity.py
    python src/strm/legacy_parity.py --negative-controls
"""

from __future__ import annotations

import ast
import json
import os
import posixpath
import re
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import types
import urllib.parse

LEGACY_COMMIT = "a422a06"
LEGACY_PATH = "guangyapan/web_server.py"
HERE = os.path.dirname(os.path.abspath(__file__))
REPO = os.path.dirname(os.path.dirname(HERE))

HARNESS_RS = r"""
use std::collections::BTreeMap;
use std::io::{self, BufRead};
use strm_check::strm::*;

fn from_hex(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16).expect("hex");
        let lo = (bytes[i + 1] as char).to_digit(16).expect("hex");
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    String::from_utf8(out).expect("utf8")
}

fn to_hex(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        out.push_str(&format!("{:02x}", b));
    }
    out
}

fn hex_opt(s: &str) -> String {
    if s == "-" { "-".to_string() } else { to_hex(&from_hex(s)) }
}

fn err_tag(e: &StrmError) -> String {
    match e {
        StrmError::EmptyOutputDir => "empty".to_string(),
        StrmError::NotStorageVolume(v) => format!("notvol\t{}", to_hex(v)),
        StrmError::IllegalPathComponent(v) => format!("illegal\t{}", to_hex(v)),
        StrmError::EscapesOutputRoot { root, candidate } => {
            format!("escape\t{}\t{}", to_hex(root), to_hex(candidate))
        }
        StrmError::MissingFileId => "missing".to_string(),
    }
}

struct ScanState {
    base: String,
    proxy: bool,
    overwrite: bool,
    clean: bool,
    keep_root: bool,
    cloud_path: String,
    single: Option<(String, String)>,
    dl_subs: bool,
    dl_meta: bool,
    items: BTreeMap<String, Vec<(String, String, i64, i64)>>,
    existing: BTreeMap<String, String>,
    planner: StrmPathPlanner,
    created: u32,
    updated: u32,
    skipped: u32,
    scanned_dirs: u32,
    scanned_files: u32,
    cleaned: u32,
    aux: Vec<String>,
}

impl ScanState {
    fn run(&mut self) -> Vec<String> {
        let base_url = "http://10.0.0.5:8998".to_string();
        let base = normalize_task_output_dir(&self.base);
        let mut lines = Vec::new();
        if let Some((fid, fname)) = self.single.clone() {
            self.scanned_files = 1;
            let planned = self.planner.plan(&base, &fname, &fid, &base_url, self.proxy);
            self.write_planned(&planned);
        } else {
            let start = resolve_start_local_dir(&base, self.keep_root, &self.cloud_path);
            let rel = initial_rel_display(if self.cloud_path.is_empty() { None } else { Some(&self.cloud_path) });
            self.scan_folder("", &rel, &start, &base_url);
            if self.clean {
                let expected: Vec<String> = self.planner.expected_keys().iter().cloned().collect();
                let mut to_remove = Vec::new();
                for key in self.existing.keys() {
                    let normalized = normalize_path_key(key, false);
                    if is_strm_file_name(normalized.rsplit('/').next().unwrap_or(""))
                        && is_within_root(&start, &normalized)
                        && !expected.contains(&normalized)
                    {
                        to_remove.push(key.clone());
                    }
                }
                for key in to_remove {
                    self.existing.remove(&key);
                    self.cleaned += 1;
                }
            }
        }
        let mut rows: Vec<(String, String)> = self.existing.iter().map(|(k, v)| {
            let rel = if let Some(rest) = k.strip_prefix(&format!("{base}/")) {
                rest.to_string()
            } else {
                k.clone()
            };
            (rel, v.clone())
        }).collect();
        rows.sort();
        for (path, content) in rows {
            lines.push(format!("FILE\t{}\t{}", to_hex(&path), to_hex(&content)));
        }
        for fid in &self.aux {
            lines.push(format!("AUX\t{}", to_hex(fid)));
        }
        lines.push(format!(
            "STAT\tcreated={}\tupdated={}\tskipped={}\tcleaned={}\tscanned_dirs={}\tscanned_files={}",
            self.created, self.updated, self.skipped, self.cleaned, self.scanned_dirs, self.scanned_files
        ));
        lines
    }

    fn write_planned(&mut self, planned: &PlannedStrm) {
        let content = strm_content(&planned.stream_url);
        match decide_strm_write(self.existing.get(&planned.strm_path).map(String::as_str), &planned.stream_url, self.overwrite) {
            StrmWriteAction::Created => {
                self.created += 1;
                self.existing.insert(planned.strm_path.clone(), content);
            }
            StrmWriteAction::Updated => {
                self.updated += 1;
                self.existing.insert(planned.strm_path.clone(), content);
            }
            StrmWriteAction::Skipped => {
                self.skipped += 1;
            }
        }
    }

    fn scan_folder(&mut self, pid: &str, rel_display: &str, local_dir: &str, base_url: &str) {
        self.scanned_dirs += 1;
        let items = self.items.get(pid).cloned().unwrap_or_default();
        for (fid, raw_fname, res_type, size) in items {
            let fname = python_strip(&raw_fname).to_string();
            if fname.is_empty() || fid.is_empty() {
                continue;
            }
            if res_type == FOLDER_RES_TYPE {
                if is_skipped_cloud_folder(&fname) {
                    continue;
                }
                let next_rel = next_rel_display(rel_display, &fname);
                let next_local = next_local_dir(local_dir, &fname);
                self.scan_folder(&fid, &next_rel, &next_local, base_url);
            } else {
                self.scanned_files += 1;
                match classify_strm_entry(&fname, size, self.dl_subs, self.dl_meta) {
                    StrmEntryKind::Video => {
                        let planned = self.planner.plan(local_dir, &fname, &fid, base_url, self.proxy);
                        self.write_planned(&planned);
                    }
                    StrmEntryKind::Subtitle | StrmEntryKind::Metadata => {
                        self.aux.push(fid);
                    }
                    StrmEntryKind::Ignore => {}
                }
            }
        }
    }
}

fn main() {
    let stdin = io::stdin();
    let mut lines = stdin.lock().lines().map(|l| l.expect("read"));
    while let Some(line) = lines.next() {
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.is_empty() {
            continue;
        }
        let out = match cols[0] {
            "sanitize" => to_hex(&sanitize_fs_name(&from_hex(cols[1]))),
            "cloud" => to_hex(&sanitize_cloud_folder_name(&from_hex(cols[1]))),
            "ignore" => if is_ignored_entry(&from_hex(cols[1])) { "1".to_string() } else { "0".to_string() },
            "split" => {
                let input = from_hex(cols[1]);
                let (stem, ext) = split_extension(&input);
                format!("{}\t{}", to_hex(stem), to_hex(ext))
            }
            "ext" => to_hex(&lower_extension(&from_hex(cols[1]))),
            "norm" => to_hex(&lexical_normpath(&from_hex(cols[1]))),
            "key_ci" => to_hex(&normalize_path_key(&from_hex(cols[1]), true)),
            "quote" => to_hex(&percent_encode_url_component(&from_hex(cols[1]))),
            "unquote" => to_hex(&percent_decode_url_component(&from_hex(cols[1]))),
            "norm_out" => to_hex(&normalize_output_dir(&from_hex(cols[1]))),
            "norm_task" => to_hex(&normalize_task_output_dir(&from_hex(cols[1]))),
            "default_out" => to_hex(&default_output_dir(&from_hex(cols[1]))),
            "join" => to_hex(&join_local_path(&from_hex(cols[1]), &from_hex(cols[2]))),
            "next_rel" => to_hex(&next_rel_display(&from_hex(cols[1]), &from_hex(cols[2]))),
            "next_local" => to_hex(&next_local_dir(&from_hex(cols[1]), &from_hex(cols[2]))),
            "start_local" => {
                let keep = cols[2] == "1";
                to_hex(&resolve_start_local_dir(&from_hex(cols[1]), keep, &from_hex(cols[3])))
            }
            "classify" => {
                let fname = from_hex(cols[1]);
                let size: i64 = cols[2].parse().expect("size");
                let subs = cols[3] == "1";
                let meta = cols[4] == "1";
                match classify_strm_entry(&fname, size, subs, meta) {
                    StrmEntryKind::Video => "video".to_string(),
                    StrmEntryKind::Subtitle => "subtitle".to_string(),
                    StrmEntryKind::Metadata => "metadata".to_string(),
                    StrmEntryKind::Ignore => "ignore".to_string(),
                }
            }
            "validate" => match validate_strm_output_dir(&from_hex(cols[1])) {
                Ok(v) => format!("OK\t{}", to_hex(&v)),
                Err(e) => format!("ERR\t{}", err_tag(&e)),
            },
            "url" => {
                let base = from_hex(cols[1]);
                let fid = from_hex(cols[2]);
                let fname = from_hex(cols[3]);
                let proxy = cols[4] == "1";
                to_hex(&build_stream_url(&base, &fid, &fname, proxy))
            }
            "fileid" => {
                let path = from_hex(cols[1]);
                let query = hex_opt(cols[2]);
                let query = if query == "-" { None } else { Some(from_hex(cols[2])) };
                match file_id_from_strm_request(&path, query.as_deref()) {
                    Ok(v) => format!("OK\t{}", to_hex(&v)),
                    Err(e) => format!("ERR\t{}", err_tag(&e)),
                }
            }
            "resolve_base" => {
                let saved = hex_opt(cols[1]);
                let saved = if saved == "-" { None } else { Some(from_hex(cols[1])) };
                let ip = from_hex(cols[2]);
                to_hex(&resolve_base_url(saved.as_deref(), &ip))
            }
            "scan" => {
                let single_fid = hex_opt(cols[7]);
                let single_name = from_hex(cols[8]);
                let single = if single_fid == "-" {
                    None
                } else {
                    Some((from_hex(cols[7]), single_name))
                };
                let mut state = ScanState {
                    base: from_hex(cols[1]),
                    proxy: cols[2] == "1",
                    overwrite: cols[3] == "1",
                    clean: cols[4] == "1",
                    keep_root: cols[5] == "1",
                    cloud_path: from_hex(cols[6]),
                    single,
                    dl_subs: cols[9] == "1",
                    dl_meta: cols[10] == "1",
                    items: BTreeMap::new(),
                    existing: BTreeMap::new(),
                    planner: StrmPathPlanner::new(),
                    created: 0,
                    updated: 0,
                    skipped: 0,
                    scanned_dirs: 0,
                    scanned_files: 0,
                    cleaned: 0,
                    aux: Vec::new(),
                };
                let base = normalize_task_output_dir(&state.base);
                while let Some(next) = lines.next() {
                    let cols: Vec<&str> = next.split('\t').collect();
                    if cols[0] == "END" {
                        break;
                    }
                    match cols[0] {
                        "EXIST" => {
                            let root = lexical_normpath(&base);
                            let rel = from_hex(cols[1]);
                            let path = lexical_normpath(&join_local_path(&root, &rel));
                            state.existing.insert(path, from_hex(cols[2]));
                        }
                        "ITEM" => {
                            let parent = from_hex(cols[1]);
                            let fid = from_hex(cols[2]);
                            let name = from_hex(cols[3]);
                            let res_type: i64 = cols[4].parse().expect("res_type");
                            let size: i64 = cols[5].parse().expect("size");
                            state.items.entry(parent).or_default().push((fid, name, res_type, size));
                        }
                        _ => panic!("unknown scan line: {}", next),
                    }
                }
                state.run().join("\n")
            }
            other => panic!("unknown command: {}", other),
        };
        println!("{}", out);
    }
}
"""


def extract_legacy():
    source = subprocess.check_output(
        ["git", "show", f"{LEGACY_COMMIT}:{LEGACY_PATH}"],
        cwd=REPO,
        text=True,
        encoding="utf-8",
    )
    tree = ast.parse(source)
    parts = []
    wanted_funcs = {"sanitize_fs_name", "is_ignored_entry"}
    wanted_assign = {"STRM_VIDEO_EXTS", "STRM_SUB_EXTS", "STRM_META_EXTS", "IGNORED_PATTERNS"}
    nested = {}
    for node in tree.body:
        if isinstance(node, ast.Assign):
            names = [t.id for t in node.targets if isinstance(t, ast.Name)]
            if any(n in wanted_assign for n in names):
                parts.append(ast.get_source_segment(source, node))
        elif isinstance(node, ast.FunctionDef) and node.name in wanted_funcs:
            parts.append(ast.get_source_segment(source, node))
        elif isinstance(node, ast.ClassDef):
            for item in node.body:
                if isinstance(item, ast.FunctionDef) and item.name in {
                    "start_strm_sync_task",
                    "_sanitize_cloud_folder_name",
                    "clear_generated_strm_files",
                }:
                    seg = textwrap.dedent(ast.get_source_segment(source, item))
                    if seg.startswith("@staticmethod"):
                        seg = seg.split("\n", 1)[1]
                    nested[item.name] = seg
    return parts, nested


def build_rust_harness(workdir: str) -> str:
    crate = os.path.join(workdir, "crate")
    os.makedirs(os.path.join(crate, "src", "strm"))
    with open(os.path.join(crate, "Cargo.toml"), "w", encoding="utf-8") as fh:
        fh.write(
            '[package]\nname = "strm_check"\nversion = "0.0.0"\nedition = "2024"\n\n'
            '[lib]\npath = "src/lib.rs"\n'
        )
    with open(os.path.join(crate, "src", "lib.rs"), "w", encoding="utf-8") as fh:
        fh.write("pub mod strm;\n")
    for name in ("mod.rs", "tests.rs"):
        shutil.copyfile(os.path.join(HERE, name), os.path.join(crate, "src", "strm", name))
    with open(os.path.join(crate, "src", "main.rs"), "w", encoding="utf-8") as fh:
        fh.write(HARNESS_RS)
    subprocess.run(
        ["cargo", "build", "--offline", "--quiet"],
        cwd=crate,
        check=True,
    )
    binary = os.path.join(crate, "target", "debug", "strm_check")
    if os.name == "nt":
        binary += ".exe"
    return binary


def hex_in(value: str) -> str:
    return value.encode("utf-8").hex()


def hex_out(value: str) -> str:
    return bytes.fromhex(value).decode("utf-8")


class LegacyEnv:
    def __init__(self):
        parts, nested = extract_legacy()
        self.ns = {"os": os, "re": re, "time": time, "urllib": urllib}
        exec("\n\n".join(parts), self.ns)
        self.start_ns = dict(self.ns)
        exec(nested["start_strm_sync_task"], self.start_ns)
        self.cloud_ns = dict(self.ns)
        exec(nested["_sanitize_cloud_folder_name"], self.cloud_ns)
        self.clear_ns = dict(self.ns)
        exec(nested["clear_generated_strm_files"], self.clear_ns)
        self.sanitize = self.ns["sanitize_fs_name"]
        self.ignore = self.ns["is_ignored_entry"]
        self.cloud = self.cloud_ns["_sanitize_cloud_folder_name"]
        self.start_sync = self.start_ns["start_strm_sync_task"]
        self.clear_method = self.clear_ns["clear_generated_strm_files"]

    def validate_output_dir(self, output_dir: str):
        out_dir = (output_dir or "").strip()
        if not out_dir:
            return ("ERR", "empty")

        class FakePath:
            def abspath(self, path):
                if not path.startswith("/"):
                    path = "/cwd/" + path
                return posixpath.normpath(path)

            def isdir(self, _path):
                return False

        fake_os = types.SimpleNamespace(
            path=FakePath(),
            walk=os.walk,
            remove=os.remove,
            sep="/",
        )
        self.clear_ns["os"] = fake_os
        app = types.SimpleNamespace(
            strm_config={"output_dir": output_dir},
            strm_status={"recentFiles": []},
            log=lambda *a, **k: None,
        )
        try:
            res = self.clear_method(app)
        finally:
            self.clear_ns["os"] = os
        if res.get("ok"):
            return ("OK", res.get("output_dir", ""))
        err = res.get("error", "")
        prefix = "输出目录不在 NAS 存储卷内，已拒绝批量删除: "
        if err.startswith(prefix):
            return ("ERR", "notvol\t" + hex_in(err[len(prefix):]))
        prefix = "输出目录不存在: "
        if err.startswith(prefix):
            return ("OK", err[len(prefix):])
        raise AssertionError(f"unexpected legacy clear response: {res!r}")

    def run_sync(self, scenario):
        class SyncThread:
            def __init__(self, target=None, daemon=None, **kwargs):
                self.target = target

            def start(self):
                if self.target:
                    self.target()

        class DummyLock:
            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

        tree = scenario["tree"]
        get_url_calls = []
        scenarios_dir = scenario["out_dir"]

        class FakeClient:
            USER_AGENT = "ua"

            def list_all_files(self, parent_id=None):
                return list(tree.get(parent_id or "", []))

            def get_download_url(self, fid):
                get_url_calls.append(fid)
                return {}

        class FakeApp:
            def __init__(self, cfg):
                self.strm_config = cfg
                self.strm_sync_lock = DummyLock()
                self.strm_cancel_flag = False
                self.strm_status = {"running": False, "logs": [], "recentFiles": []}
                self.client = FakeClient()
                self._last_scheduled_sync_ts = 0

            def _add_strm_log(self, msg):
                self.strm_status.setdefault("logs", []).append(msg)

            def log(self, *args, **kwargs):
                pass

        cfg = {
            "enabled": True,
            "base_url": "http://10.0.0.5:8998/",
            "output_dir": scenarios_dir.replace("\\", "/"),
            "cloud_parent_id": "",
            "cloud_folder_path": scenario.get("cloud_folder_path", "全部文件"),
            "download_subtitles": scenario.get("dl_subs", False),
            "download_metadata": scenario.get("dl_meta", False),
            "overwrite": scenario.get("overwrite", True),
            "clean_orphans": scenario.get("clean", False),
            "auto_sync_offline": True,
            "schedule_interval_min": 0,
            "use_proxy": scenario.get("proxy", False),
        }
        app = FakeApp(cfg)
        self.start_ns["threading"] = types.SimpleNamespace(Thread=SyncThread)
        self.start_ns["fix_permissions"] = lambda _p: None
        self.start_ns["detect_local_ip"] = lambda: "10.0.0.5"
        kwargs = {}
        if scenario.get("single"):
            kwargs["single_file"] = scenario["single"]
        if scenario.get("keep_root"):
            kwargs["keep_root_folder"] = True
        res = self.start_sync(app, **kwargs)
        assert res.get("started"), res
        status = app.strm_status
        files = {}
        for root, _dirs, names in os.walk(scenarios_dir):
            for name in names:
                full = os.path.join(root, name)
                rel = os.path.relpath(full, scenarios_dir).replace("\\", "/")
                with open(full, "r", encoding="utf-8", errors="replace") as fh:
                    files[rel] = fh.read()
        lines = []
        for rel in sorted(files):
            lines.append(f"FILE\t{hex_in(rel)}\t{hex_in(files[rel])}")
        for fid in get_url_calls:
            lines.append(f"AUX\t{hex_in(fid)}")
        lines.append(
            "STAT\tcreated={}\tupdated={}\tskipped={}\tcleaned={}\tscanned_dirs={}\tscanned_files={}".format(
                status.get("createdStrm", 0),
                status.get("updatedStrm", 0),
                status.get("skippedStrm", 0),
                status.get("cleanedFiles", 0),
                status.get("scannedDirs", 0),
                status.get("scannedFiles", 0),
            )
        )
        return lines


def rust_scan_input(base_dir: str, scenario) -> list[str]:
    single_fid = hex_in(scenario["single"]["fileId"]) if scenario.get("single") else "-"
    single_name = hex_in(scenario["single"]["fileName"]) if scenario.get("single") else ""
    lines = [
        "\t".join(
            [
                "scan",
                hex_in(base_dir.replace("\\", "/")),
                "1" if scenario.get("proxy") else "0",
                "1" if scenario.get("overwrite", True) else "0",
                "1" if scenario.get("clean") else "0",
                "1" if scenario.get("keep_root") else "0",
                hex_in(scenario.get("cloud_folder_path", "全部文件")),
                single_fid,
                single_name,
                "1" if scenario.get("dl_subs", False) else "0",
                "1" if scenario.get("dl_meta", False) else "0",
            ]
        )
    ]
    for rel, content in scenario.get("existing", {}).items():
        lines.append("\t".join(["EXIST", hex_in(rel), hex_in(content)]))
    for parent, items in scenario["tree"].items():
        for item in items:
            lines.append(
                "\t".join(
                    [
                        "ITEM",
                        hex_in(parent),
                        hex_in(item.get("fileId", "")),
                        hex_in(item.get("fileName", "")),
                        str(item.get("resType", 1)),
                        str(item.get("fileSize", 0)),
                    ]
                )
            )
    lines.append("END")
    return lines


def pure_cases():
    """(command line, legacy expected output line) pairs."""
    cases = []

    def add(cmd, expected):
        cases.append((cmd, expected))

    sanitize_inputs = [
        "", "   ", "a/b\\c:d\0e", " .. ", "..", ".", "foo", ".hidden",
        "a*?\"<>|", "CON", "  x  ", "\t\nx\r", "保险箱", "a\u3000b",
        "\u00a0x\u00a0", "\u001cfoo\u001f", "\u200bx\u200b", "\0x\0",
        "剧集:2024/第一季", "😀 film.mp4", "a\x85b",
    ]
    for value in sanitize_inputs:
        add(f"sanitize\t{hex_in(value)}", hex_in(env.sanitize(value)))

    cloud_inputs = [
        "", "  ", "...", "  a/b:c  ", "..foo..", "a\0b", "a\r\nb\tc",
        "a.b ", "a//b::c\r\nd", "x" * 121, "😀" * 130, 'a/b\\c:d*e?f"g<h>i|j',
    ]
    for value in cloud_inputs:
        add(f"cloud\t{hex_in(value)}", hex_in(env.cloud(value)))

    ignore_inputs = [
        "", " ", " @eaDir ", "Thumbs.db", "desktop.ini", ".git", ".svn",
        ".hg", "__MACOSX", "._foo", ".upload_tmp_x", ".stversions",
        ".debris", "\u3000@eaDir\u3000", "foo", "..", ".", "@eaDir2",
        ".hidden", "保险箱",
    ]
    for value in ignore_inputs:
        add(f"ignore\t{hex_in(value)}", "1" if env.ignore(value) else "0")

    split_inputs = [
        "movie.mp4", "Movie.MP4", "a.tar.gz", "...mp4", "..mp4", ".hidden",
        "a.", "a..b", ".mp4", "a...", "无后缀", "dir/.hidden",
        "dir/.hidden.mkv", "a/b.", "", "a\\b.c",
    ]
    for value in split_inputs:
        stem, ext = posixpath.splitext(value)
        add(f"split\t{hex_in(value)}", f"{hex_in(stem)}\t{hex_in(ext)}")
        legacy_ext = value.rsplit(".", 1)[-1].lower() if "." in value else ""
        add(f"ext\t{hex_in(value)}", hex_in(legacy_ext))

    norm_inputs = [
        "", ".", "/", "//", "///", "/a/b/../c", "//a//b/./c/", "a/../../b",
        "../../a", "/../a", "/vol1/1000/下载/STRM影视库/", "./a//b",
        "C:/x/../y", "C:\\x\\..\\y", "///a",
    ]
    for value in norm_inputs:
        add(f"norm\t{hex_in(value)}", hex_in(posixpath.normpath(value)))
    for value in ["/Vol1/1000/A.STRM", "C:/Output/STRM/Movie.StrM", "c:\\A\\B.STRM"]:
        # Windows host normcase: '/'-to-'\\' then lower; our key uses '/'.
        expected = posixpath.normpath(value.replace("\\", "/")).lower()
        add(f"key_ci\t{hex_in(value)}", hex_in(expected))

    for value in [
        "file 1.mp4", "a/b?c=1&d", "中文.mkv", "a~b_c-d.e", "100%",
        "!*'()", "", "😀 .mp4", "+&=",
    ]:
        add(f"quote\t{hex_in(value)}", hex_in(urllib.parse.quote(value, safe="")))
    for value in [
        "%E4%B8%AD%E6%96%87.mkv", "a+b", "%ZZ", "%2F", "%E4%B8", "%", "%2",
        "%2520", "a%2fb", "abc", "😀%20x", "%E0%A4%A",
    ]:
        add(f"unquote\t{hex_in(value)}", hex_in(urllib.parse.unquote(value)))

    for value in ["  /vol1/1000/strm/\\\\  ", "/vol1/a\\b//", "", " /vol1/a/ "]:
        add(f"norm_out\t{hex_in(value)}", hex_in(value.strip().rstrip("/\\").replace("\\", "/")))
        add(f"norm_task\t{hex_in(value)}", hex_in(value.rstrip("/\\").replace("\\", "/")))
    for value in ["/vol1/1000/下载", "/vol1/1000/下载/", "", "/", "C:\\x"]:
        legacy_default = (posixpath.join(value, "STRM影视库")).replace("\\", "/")
        add(f"default_out\t{hex_in(value)}", hex_in(legacy_default))
    for base, name in [("/vol1/a", "b"), ("/vol1/a/", "b"), ("", "b"), ("/", "b"), ("/a", "/abs/b")]:
        add(f"join\t{hex_in(base)}\t{hex_in(name)}", hex_in((posixpath.join(base, name)).replace("\\", "/")))
    for parent, name in [("全部文件", "电影"), ("", "电影"), ("a/b", " c ")]:
        legacy = f"{parent}/{name}" if parent else name
        add(f"next_rel\t{hex_in(parent)}\t{hex_in(name)}", hex_in(legacy))
    for base, name in [("/vol1/1000/strm", "A"), ("/vol1/1000/strm/", "剧集:2024/第一季"), ("", "A")]:
        legacy = posixpath.join(base, env.sanitize(name)).replace("\\", "/")
        add(f"next_local\t{hex_in(base)}\t{hex_in(name)}", hex_in(legacy))
    for base, keep, path in [
        ("/vol1/1000/strm", False, "/网盘/电影"),
        ("/vol1/1000/strm", True, "/网盘/电影"),
        ("/vol1/1000/strm", True, "全部文件"),
        ("/vol1/1000/strm", True, "/网盘/电影/"),
        ("/vol1/1000/strm", True, " 电影 "),
        ("/vol1/1000/strm", True, "A/剧集:1"),
    ]:
        start = base
        if keep and path and path != "全部文件":
            root_name = path.split("/")[-1].strip()
            if root_name and root_name != "全部文件":
                start = posixpath.join(base, env.sanitize(root_name)).replace("\\", "/")
        add(
            f"start_local\t{hex_in(base)}\t{'1' if keep else '0'}\t{hex_in(path)}",
            hex_in(start),
        )

    classify_cases = [
        ("A.MP4", 0, 0, 0), ("  B.MKV  ", 0, 0, 0), ("sub.srt", 30 * 1024 * 1024, 1, 0),
        ("sub.srt", 30 * 1024 * 1024 + 1, 1, 0), ("sub.srt", 10, 0, 1),
        ("sub.srt", -1, 1, 0), ("poster.jpg", 20 * 1024 * 1024, 0, 1),
        ("poster.jpg", 20 * 1024 * 1024 + 1, 0, 1), ("poster.jpg", 5, 1, 0),
        ("movie.mp4", 0, 1, 1), ("notes.nfo", 0, 0, 0), ("x.strm", 0, 1, 1),
        ("海报.NFO", 1, 0, 1), ("a.srt", 0, 1, 1), ("a.ssa", 0, 1, 1),
    ]

    def legacy_kind(fname, size, subs, meta):
        clean = fname.strip()
        ext = clean.rsplit(".", 1)[-1].lower() if "." in clean else ""
        if ext in env.ns["STRM_VIDEO_EXTS"]:
            return "video"
        if subs and ext in env.ns["STRM_SUB_EXTS"] and size <= 30 * 1024 * 1024:
            return "subtitle"
        if meta and ext in env.ns["STRM_META_EXTS"] and size <= 20 * 1024 * 1024:
            return "metadata"
        return "ignore"

    for fname, size, subs, meta in classify_cases:
        add(
            f"classify\t{hex_in(fname)}\t{size}\t{subs}\t{meta}",
            legacy_kind(fname, size, subs, meta),
        )

    validate_cases = [
        "/vol1/1000/strm", "  /vol1/1000/strm/  ", "/vol01/1/a",
        "/vol1/1000/a/../b", "//vol2//1000//a", "/vol1\\1000\\a",
        "/vol١/1000/a", "", "   ", "/vol1/1000", "/vol1", "/volume1/1000/a",
        "/Vol1/1000/a", "/vol/1000/a", "/vol1/1000/..", "/vol1/1/a/../..",
        "vol1/1000/a", "\\vol1\\1000\\a", "/tmp/vol1/1000/a",
    ]
    for value in validate_cases:
        kind, detail = env.validate_output_dir(value)
        if kind == "OK":
            detail = hex_in(detail)
        add(f"validate\t{hex_in(value)}", f"{kind}\t{detail}")

    url_cases = [
        ("http://10.0.0.5:8998/", "f1", "Movie 1.MP4", 0),
        ("http://10.0.0.5:8998", "中文 id", "电影/一.mp4", 1),
        ("http://nas:8998///", "f 2", "  B.MKV  ", 0),
    ]
    for base, fid, fname, proxy in url_cases:
        legacy = "{}/strm/{}/{}{}".format(
            base.rstrip("/"),
            urllib.parse.quote(fid, safe=""),
            urllib.parse.quote(fname, safe=""),
            "?proxy=1" if proxy else "",
        )
        add(
            f"url\t{hex_in(base)}\t{hex_in(fid)}\t{hex_in(fname)}\t{proxy}",
            hex_in(legacy),
        )

    fileid_cases = [
        ("/strm/f1/Movie.mp4", None), ("/strm/abc%20def/name", "q"),
        ("/strm/%E4%B8%AD/x", None), ("/strm//x", " q1 "),
        ("/api/strm/stream", " q2 "), ("/strm", "q3"),
        ("/strm/", None), ("/api/strm/stream", None),
        ("/strm/f1", None), ("/strm/%E4%B8%AD%E6%96%87/name", ""),
    ]
    for path, query in fileid_cases:
        file_id = ""
        if path.startswith("/strm/"):
            parts = path.split("/")
            if len(parts) > 2:
                file_id = urllib.parse.unquote(parts[2]).strip()
        if not file_id:
            file_id = (query or "").strip()
        if not file_id:
            expected = "ERR\tmissing"
        else:
            expected = f"OK\t{hex_in(file_id)}"
        qfield = "-" if query is None else hex_in(query)
        add(f"fileid\t{hex_in(path)}\t{qfield}", expected)

    for saved, ip in [(None, "10.0.0.5"), ("", "10.0.0.5"), ("http://nas:8998/", "10.0.0.5"), (" ", "10.0.0.5")]:
        base = saved if saved else f"http://{ip}:8998"
        expected = base.rstrip("/")
        sfield = "-" if saved is None else hex_in(saved)
        add(f"resolve_base\t{sfield}\t{hex_in(ip)}", hex_in(expected))

    return cases


def sync_scenarios():
    scenarios = [
        {
            "name": "nested-conflicts-sanitize",
            "tree": {
                "": [
                    {"fileName": "Movies", "fileId": "d1", "resType": 2},
                    {"fileName": "保险箱", "fileId": "d3", "resType": 2},
                    {"fileName": "A.mp4", "fileId": "f1", "resType": 1, "fileSize": 100},
                    {"fileName": "  B.MKV  ", "fileId": "f2", "resType": 1, "fileSize": 200},
                    {"fileName": "Dup.mkv", "fileId": "g1", "resType": 1, "fileSize": 1},
                    {"fileName": "Dup.MKV", "fileId": "g2", "resType": 1, "fileSize": 1},
                    {"fileName": "Dup.Mkv", "fileId": "g3", "resType": 1, "fileSize": 1},
                ],
                "d1": [
                    {"fileName": "A.mkv", "fileId": "f3", "resType": 1, "fileSize": 300},
                    {"fileName": "剧集:2024", "fileId": "d2", "resType": 2},
                ],
                "d2": [
                    {"fileName": "E01.MP4", "fileId": "f4", "resType": 1, "fileSize": 400},
                ],
                "d3": [
                    {"fileName": "hidden.mp4", "fileId": "fx", "resType": 1, "fileSize": 1},
                ],
            },
            "dl_subs": True,
            "dl_meta": True,
        },
        {
            "name": "overwrite-skip-clean",
            "tree": {
                "": [
                    {"fileName": "Keep.mp4", "fileId": "k1", "resType": 1, "fileSize": 1},
                    {"fileName": "Change.mp4", "fileId": "c1", "resType": 1, "fileSize": 1},
                    {"fileName": "Same.mp4", "fileId": "s1", "resType": 1, "fileSize": 1},
                ],
            },
            "existing": {
                "Keep.mp4.strm": "old-keep\n",
                "Change.strm": "old-change\n",
                "Same.strm": "http://10.0.0.5:8998/strm/s1/Same.mp4\n",
                "Orphan.strm": "orphan\n",
                "Nested/Deep.strm": "deep\n",
            },
            "overwrite": False,
            "clean": True,
        },
        {
            "name": "overwrite-true-and-clean",
            "tree": {
                "": [
                    {"fileName": "Change.mp4", "fileId": "c1", "resType": 1, "fileSize": 1},
                    {"fileName": "Same.mp4", "fileId": "s1", "resType": 1, "fileSize": 1},
                ],
            },
            "existing": {
                "Change.strm": "old-change\n",
                "Same.strm": "http://10.0.0.5:8998/strm/s1/Same.mp4\n",
                "Orphan.strm": "orphan\n",
            },
            "overwrite": True,
            "clean": True,
        },
        {
            "name": "keep-root-folder",
            "tree": {
                "": [{"fileName": "Movie.mp4", "fileId": "m1", "resType": 1, "fileSize": 1}],
            },
            "cloud_folder_path": "/网盘/电影",
            "keep_root": True,
        },
        {
            "name": "single-file-untrimmed",
            "tree": {},
            "single": {"fileId": "s 1", "fileName": "  B.MKV  "},
            "proxy": True,
        },
        {
            "name": "aux-size-caps",
            "tree": {
                "": [
                    {"fileName": "sub-a.srt", "fileId": "s1", "resType": 1, "fileSize": 30 * 1024 * 1024},
                    {"fileName": "sub-b.srt", "fileId": "s2", "resType": 1, "fileSize": 30 * 1024 * 1024 + 1},
                    {"fileName": "meta-a.jpg", "fileId": "m1", "resType": 1, "fileSize": 20 * 1024 * 1024},
                    {"fileName": "meta-b.jpg", "fileId": "m2", "resType": 1, "fileSize": 20 * 1024 * 1024 + 1},
                    {"fileName": "skip.strm", "fileId": "x1", "resType": 1, "fileSize": 1},
                    {"fileName": "保险箱", "fileId": "x2", "resType": 1, "fileSize": 1},
                ],
            },
            "dl_subs": True,
            "dl_meta": True,
        },
        {
            "name": "ignore-rules-not-applied-to-cloud-scan",
            "tree": {
                "": [
                    {"fileName": "@eaDir", "fileId": "d1", "resType": 2},
                    {"fileName": "._weird.mp4", "fileId": "w1", "resType": 1, "fileSize": 1},
                    {"fileName": "Thumbs.db", "fileId": "w2", "resType": 1, "fileSize": 1},
                ],
                "d1": [
                    {"fileName": "inside.mp4", "fileId": "w3", "resType": 1, "fileSize": 1},
                ],
            },
        },
        {
            "name": "empty-folder-and-missing-fields",
            "tree": {
                "": [
                    {"fileName": "   ", "fileId": "e1", "resType": 1, "fileSize": 1},
                    {"fileName": "NoFid.mp4", "fileId": "", "resType": 1, "fileSize": 1},
                    {"fileName": "EmptyDir", "fileId": "d1", "resType": 2},
                ],
                "d1": [],
            },
        },
    ]
    return scenarios


def run_parity() -> int:
    global env
    env = LegacyEnv()
    failures = 0
    with tempfile.TemporaryDirectory(prefix="strm_parity_") as workdir:
        binary = build_rust_harness(workdir)
        commands = []
        expected_lines = []
        cases = pure_cases()
        for cmd, expected in cases:
            commands.append(cmd)
            expected_lines.append(expected)
        rust_proc = subprocess.run(
            [binary],
            input="\n".join(commands) + "\n",
            text=True,
            encoding="utf-8",
            capture_output=True,
        )
        if rust_proc.returncode != 0:
            print(rust_proc.stderr)
            return 2
        actual_lines = rust_proc.stdout.splitlines()
        if len(actual_lines) != len(expected_lines):
            print(f"pure line count mismatch: {len(actual_lines)} vs {len(expected_lines)}")
            return 2
        pure_ok = 0
        for (cmd, expected), actual in zip(cases, actual_lines):
            same = actual == expected
            if not same and cmd.startswith("validate\t"):
                raw = bytes.fromhex(cmd.split("\t")[1]).decode("utf-8")
                if not raw.strip().startswith("/"):
                    same = expected.split("\t")[:2] == actual.split("\t")[:2]
            if not same:
                failures += 1
                name = cmd.split("\t")[0]
                print(f"PURE MISMATCH {name}: legacy={expected!r} rust={actual!r}")
            else:
                pure_ok += 1
        print(f"PURE_CASES OK={pure_ok}/{len(cases)}")

        # Legacy start_strm_sync_task scenarios.
        for scenario in sync_scenarios():
            out_dir = os.path.join(workdir, scenario["name"])
            os.makedirs(out_dir)
            for rel, content in scenario.get("existing", {}).items():
                full = os.path.join(out_dir, rel)
                os.makedirs(os.path.dirname(full), exist_ok=True)
                with open(full, "w", encoding="utf-8") as fh:
                    fh.write(content)
            legacy_lines = env.run_sync(dict(scenario, out_dir=out_dir))
            scan_input = "\n".join(rust_scan_input(out_dir, scenario)) + "\n"
            rust_proc = subprocess.run(
                [binary],
                input=scan_input,
                text=True,
                encoding="utf-8",
                capture_output=True,
            )
            if rust_proc.returncode != 0:
                print(f"SCENARIO {scenario['name']} harness error:\n{rust_proc.stderr}")
                failures += 1
                continue
            rust_lines = [line for line in rust_proc.stdout.splitlines() if line]
            if legacy_lines != rust_lines:
                failures += 1
                print(f"SCENARIO MISMATCH {scenario['name']}")
                print("  legacy:", legacy_lines)
                print("  rust:  ", rust_lines)
            else:
                print(f"SCENARIO OK {scenario['name']} rows={len(rust_lines)}")
    print("PARITY", "OK" if failures == 0 else f"FAILED({failures})")
    return 0 if failures == 0 else 1


def run_negative_controls() -> int:
    """Break specific module rules in a temp copy and require tests to fail."""
    controls = [
        ("sanitize_replaces_less", "            '/' | '\\\\' | ':' | '\\0' => replaced.push('_'),", "            '/' | ':' => replaced.push('_'),"),
        ("subtitle_cap_off_by_one", "pub const SUBTITLE_MAX_BYTES: i64 = 30 * 1024 * 1024;", "pub const SUBTITLE_MAX_BYTES: i64 = 30 * 1024 * 1024 - 1;"),
        ("url_drops_proxy", "let proxy_query = if use_proxy { \"?proxy=1\" } else { \"\" };", "let proxy_query = \"\";"),
        ("planner_no_collision_retry", "if let Some(owner) = self.owners.get(&path_key)\n            && owner != file_id", "if let Some(owner) = self.owners.get(&path_key)\n            && owner == file_id"),
        ("volume_guard_skips_digit_check", "&& parts[0][3..].chars().all(is_python_digit);", "&& true;"),
    ]
    failed = 0
    for name, old, new in controls:
        with tempfile.TemporaryDirectory(prefix="strm_neg_") as workdir:
            crate = os.path.join(workdir, "crate")
            os.makedirs(os.path.join(crate, "src", "strm"))
            with open(os.path.join(crate, "Cargo.toml"), "w", encoding="utf-8") as fh:
                fh.write(
                    '[package]\nname = "strm_neg"\nversion = "0.0.0"\nedition = "2024"\n\n'
                    '[lib]\npath = "src/lib.rs"\n'
                )
            with open(os.path.join(crate, "src", "lib.rs"), "w", encoding="utf-8") as fh:
                fh.write("pub mod strm;\n")
            with open(os.path.join(HERE, "mod.rs"), "r", encoding="utf-8") as fh:
                source = fh.read()
            if old not in source:
                print(f"NEGATIVE CONTROL {name}: mutation target not found")
                failed += 1
                continue
            with open(os.path.join(crate, "src", "strm", "mod.rs"), "w", encoding="utf-8") as fh:
                fh.write(source.replace(old, new, 1))
            shutil.copyfile(
                os.path.join(HERE, "tests.rs"),
                os.path.join(crate, "src", "strm", "tests.rs"),
            )
            proc = subprocess.run(
                ["cargo", "test", "--offline", "--quiet"],
                cwd=crate,
                text=True,
                encoding="utf-8",
                capture_output=True,
            )
            if proc.returncode == 0:
                print(f"NEGATIVE CONTROL FAILED (mutation survived): {name}")
                failed += 1
            else:
                print(f"NEGATIVE CONTROL OK (tests caught mutation): {name}")
    print("NEGATIVE_CONTROLS", "OK" if failed == 0 else f"FAILED({failed})")
    return 0 if failed == 0 else 1


if __name__ == "__main__":
    if "--negative-controls" in sys.argv:
        sys.exit(run_negative_controls())
    sys.exit(run_parity())