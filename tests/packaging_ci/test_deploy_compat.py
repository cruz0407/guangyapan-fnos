"""D25 deployment compatibility checks: GLIBC, binding, package identity.

These tests are isolated (no network, no real NAS) and guard the three field
issues found on the fnOS device:

1. Debian 12 / glibc <= 2.36 symbol compatibility (parser + CI wiring).
2. Rust server binds LAN-reachable 0.0.0.0 by default with BIND_ADDR override.
3. Rust FPK has independent appid/version/port and does not alter the legacy
   Python package (guangyapan/1.2.19/8998).
"""

from __future__ import annotations

import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

from tests.packaging_ci import check_glibc

REPO_ROOT = Path(__file__).resolve().parents[2]
RUST_MANIFEST = REPO_ROOT / "packaging" / "rust" / "manifest"
RUST_UI_CONFIG = REPO_ROOT / "packaging" / "rust" / "ui" / "config"
RUST_CMD_DIR = REPO_ROOT / "packaging" / "rust" / "cmd"
LEGACY_MANIFEST = REPO_ROOT / "manifest"
BASH = shutil.which("bash")

EXPECTED_RUST_APPID = "guangyapan-rust"
EXPECTED_RUST_PORT = "8999"
EXPECTED_RUST_VERSION = "1.4.2"
EXPECTED_LEGACY_APPID = "guangyapan"
EXPECTED_LEGACY_PORT = "8998"

# D67: every apt-get command in any workflow must be timeout-wrapped, guarded
# by a tool/module detection check and live in a step capped by
# `timeout-minutes: 10`.
BARE_APT_COMMAND = re.compile(r"(?m)^\s*(?:if\s+!\s+)?(?:sudo\s+)?apt-get\b")
BOUNDED_APT_COMMAND = re.compile(
    r"^\s*(?:if\s+!\s+)?sudo\s+timeout\s+\d+s\s+apt-get\b"
)
APT_COMMAND_LINE = re.compile(r"\bapt-get\s+(?:install|update|\"|'|-o\b)")
APT_GUARD_TOKENS = (
    "command -v",
    "import cryptography",
    "require_tool",
    "require_arm64_cross",
    "PACKAGES=(",
)
WORKFLOWS_WITH_APT = {
    ".github/workflows/offline-parity-ci.yml",
    ".github/workflows/packaging-ci.yml",
    ".github/workflows/release.yml",
    ".github/workflows/rust-ci.yml",
}


def workflow_step_blocks(text: str) -> list[tuple[int, str]]:
    """Return (1-based start line, block text) for every workflow step.

    A `steps:` entry starts at `- name:`/`- uses:`/`- run:` with at most 8
    leading spaces; the block ends at the next non-blank line indented no
    deeper than the step item itself (sibling key, next step or next job).
    """
    lines = text.splitlines()
    starts = [
        index
        for index, line in enumerate(lines)
        if re.match(r"^ {0,8}- (?:name|uses|run):", line)
    ]
    blocks: list[tuple[int, str]] = []
    for start in starts:
        step_indent = len(lines[start]) - len(lines[start].lstrip())
        end = len(lines)
        for index in range(start + 1, len(lines)):
            line = lines[index]
            if not line.strip():
                continue
            indent = len(line) - len(line.lstrip())
            if indent <= step_indent:
                end = index
                break
        blocks.append((start + 1, "\n".join(lines[start:end])))
    return blocks


def parse_fields(path: Path) -> dict[str, str]:
    fields: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8").splitlines():
        if "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value.startswith('"') and value.endswith('"'):
            value = value[1:-1]
        fields[key.strip()] = value
    return fields


def version_key(value: str) -> tuple[int, ...]:
    return tuple(int(part) for part in re.findall(r"\d+", value)[:3])


class GlibcSymbolCheckTests(unittest.TestCase):
    def test_parses_readelf_and_objdump_versions_and_finds_max(self) -> None:
        sample = """
         000000: Version: 1  File: libc.so.6  Cnt: 3
         0x0010:   Name: GLIBC_2.34  Flags: none  Version: 3
         0x0020:   Name: GLIBC_2.2.5  Flags: none  Version: 4
         0x0030:   Name: GLIBC_2.38  Flags: none  Version: 5
         0x0040:   Name: GLIBC_PRIVATE  Flags: none  Version: 6
        """
        versions = check_glibc.glibc_versions(sample)
        self.assertEqual(
            versions, [(2, 2, 5), (2, 34), (2, 38)]
        )
        self.assertEqual(check_glibc.max_glibc_version(sample), (2, 38))
        self.assertEqual(
            check_glibc.max_glibc_version("(GLIBC_2.35) ... (GLIBC_2.34)"),
            (2, 35),
        )
        self.assertIsNone(check_glibc.max_glibc_version("no version markers"))

    def test_rejects_glibc_above_236_and_accepts_236(self) -> None:
        with tempfile.TemporaryDirectory(prefix="gyp_glibc_test_") as temp_dir:
            fake_elf = Path(temp_dir) / "guangyapan-rs"
            fake_elf.write_bytes(b"\x7fELF")
            with (
                mock.patch.object(
                    check_glibc,
                    "_run_tool",
                    return_value="Name: GLIBC_2.38  Flags: none\n",
                ),
                self.assertRaises(RuntimeError) as raised,
            ):
                check_glibc.verify_binary(
                    fake_elf,
                    (2, 36),
                    label="fake",
                    tool="readelf",
                )
            self.assertIn("exceeds allowed <= 2.36", str(raised.exception))

            with mock.patch.object(
                check_glibc,
                "_run_tool",
                return_value="(GLIBC_2.36) (GLIBC_2.34)\n",
            ):
                max_version, _, used = check_glibc.verify_binary(
                    fake_elf,
                    (2, 36),
                    label="fake",
                    tool="objdump",
                )
            self.assertEqual(max_version, (2, 36))
            self.assertEqual(used, "objdump")

    def test_fails_when_no_glibc_symbols_are_found(self) -> None:
        with tempfile.TemporaryDirectory(prefix="gyp_glibc_test_") as temp_dir:
            fake_elf = Path(temp_dir) / "guangyapan-rs"
            fake_elf.write_bytes(b"\x7fELF")
            with (
                mock.patch.object(
                    check_glibc, "_run_tool", return_value="nothing\n"
                ),
                self.assertRaises(RuntimeError),
            ):
                check_glibc.verify_binary(
                    fake_elf, (2, 36), label="fake", tool="readelf"
                )


class BindingConfigTests(unittest.TestCase):
    def setUp(self) -> None:
        self.main_rs = (REPO_ROOT / "src" / "main.rs").read_text(encoding="utf-8")

    def test_default_bind_is_unspecified_lan_and_env_override_exists(self) -> None:
        self.assertIn('const DEFAULT_BIND_ADDR: &str = "0.0.0.0";', self.main_rs)
        self.assertIn('env::var("BIND_ADDR")', self.main_rs)
        self.assertIn("TcpListener::bind(SocketAddr::new(bind_addr, listen_port))", self.main_rs)
        self.assertNotIn("TcpListener::bind((Ipv4Addr::LOCALHOST, listen_port))", self.main_rs)

    def test_binding_does_not_disable_auth_or_tls(self) -> None:
        self.assertIn("web::routes(state)", self.main_rs)
        self.assertNotRegex(
            self.main_rs, r"(?i)disable_auth|no_auth|insecure|danger_accept_invalid"
        )
        # Outbound cloud/version TLS client must still enforce rustls/cert checks.
        version_routes = (REPO_ROOT / "src" / "version_routes.rs").read_text(
            encoding="utf-8"
        )
        self.assertIn(".https_only(true)", version_routes)
        self.assertIn("tls_certs_only", version_routes)


class PackageIdentityTests(unittest.TestCase):
    def test_rust_and_legacy_manifests_are_independent(self) -> None:
        rust = parse_fields(RUST_MANIFEST)
        legacy = parse_fields(LEGACY_MANIFEST)
        self.assertEqual(rust["appname"], EXPECTED_RUST_APPID)
        self.assertEqual(rust["service_port"], EXPECTED_RUST_PORT)
        self.assertEqual(rust["version"], EXPECTED_RUST_VERSION)
        self.assertTrue(3 <= len(rust["appname"]) <= 32)
        self.assertRegex(rust["appname"], r"^[a-z0-9][a-z0-9._-]*$")
        self.assertIn("rust", rust["appname"])
        self.assertNotEqual(rust["appname"], legacy["appname"])
        self.assertNotEqual(rust["service_port"], legacy["service_port"])
        self.assertNotEqual(rust["version"], legacy["version"])
        self.assertGreater(
            version_key(rust["version"]), version_key(legacy["version"])
        )
        self.assertEqual(rust["display_name"], "光鸭网盘 (Rust 版)")
        self.assertNotIn("测试", rust["display_name"])
        self.assertNotIn("测试", rust["desc"])
        self.assertTrue(rust["desc"].startswith("光鸭网盘 fnOS 原生适配版"))
        self.assertTrue(rust["changelog"].startswith(f"{EXPECTED_RUST_VERSION}:"))
        self.assertNotIn("测试", rust["changelog"])
        self.assertEqual(
            rust["desktop_applaunchname"], f"{rust['appname']}.Application"
        )
        self.assertNotEqual(
            rust["desktop_applaunchname"], legacy["desktop_applaunchname"]
        )
        self.assertEqual(legacy["appname"], EXPECTED_LEGACY_APPID)
        self.assertEqual(legacy["service_port"], EXPECTED_LEGACY_PORT)
        self.assertEqual(legacy["version"], "1.2.19")

    def test_rust_ui_config_matches_manifest_entry_and_port(self) -> None:
        rust = parse_fields(RUST_MANIFEST)
        ui = json.loads(RUST_UI_CONFIG.read_text(encoding="utf-8"))
        apps = ui[".url"]
        self.assertIn(rust["desktop_applaunchname"], apps)
        self.assertNotIn("guangyapan.Application", apps)
        cfg = apps[rust["desktop_applaunchname"]]
        self.assertEqual(str(cfg["port"]), rust["service_port"])
        self.assertEqual(cfg["url"], "/")
        self.assertEqual(cfg["title"], "光鸭网盘 (Rust 版)")
        self.assertNotIn("测试", cfg["title"])
        self.assertNotIn("测试", cfg["desc"])

    def test_legacy_python_package_inputs_untouched(self) -> None:
        legacy_manifest = LEGACY_MANIFEST.read_text(encoding="utf-8")
        self.assertIn('appname="guangyapan"', legacy_manifest)
        self.assertIn('version="1.2.19"', legacy_manifest)
        self.assertIn('service_port="8998"', legacy_manifest)
        legacy_cmd = (REPO_ROOT / "cmd" / "main").read_text(encoding="utf-8")
        self.assertIn("APP_PORT=8998", legacy_cmd)
        legacy_ui = json.loads(
            (REPO_ROOT / "ui" / "config").read_text(encoding="utf-8")
        )
        self.assertIn("guangyapan.Application", legacy_ui[".url"])
        self.assertEqual(legacy_ui[".url"]["guangyapan.Application"]["port"], "8998")
        build_fpk = (REPO_ROOT / "build_fpk.py").read_text(encoding="utf-8")
        self.assertIn('VERSION = "1.2.19"', build_fpk)


class ProductionReleaseTests(unittest.TestCase):
    BANNED_TERMS = (
        "1.3.0-rust.1",
        "测试版",
        "未测试",
        "未验证",
        "尚未发布",
        "开发快照",
        "未接通",
    )
    PRODUCTION_DOCS = (
        "README.md",
        "RELEASE_NOTES.md",
        "packaging/README.md",
        "packaging/CI.md",
        "docs/部署说明.md",
        "packaging/rust/manifest",
        "packaging/rust/ui/config",
        "packaging/build_fpk.sh",
        ".github/workflows/release.yml",
        ".github/workflows/packaging-ci.yml",
        "tests/packaging_ci/verify_fpk.py",
        "tests/packaging_ci/debian12_smoke.sh",
    )

    def test_production_docs_have_no_stale_or_self_negating_terms(self) -> None:
        for rel in self.PRODUCTION_DOCS:
            text = (REPO_ROOT / rel).read_text(encoding="utf-8")
            for term in self.BANNED_TERMS:
                with self.subTest(file=rel, term=term):
                    self.assertNotIn(term, text)

    def test_manifest_and_desktop_entry_are_production_1_3_13(self) -> None:
        rust = parse_fields(RUST_MANIFEST)
        self.assertEqual(rust["version"], EXPECTED_RUST_VERSION)
        self.assertEqual(rust["appname"], "guangyapan-rust")
        self.assertEqual(rust["service_port"], "8999")
        ui = json.loads(RUST_UI_CONFIG.read_text(encoding="utf-8"))
        cfg = ui[".url"]["guangyapan-rust.Application"]
        self.assertEqual(cfg["title"], "光鸭网盘 (Rust 版)")
        self.assertEqual(str(cfg["port"]), "8999")

    def test_release_workflow_builds_and_publishes_rust_fpk(self) -> None:
        workflow = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(
            encoding="utf-8"
        )
        for needle in (
            "workflow_dispatch:",
            "tag_name:",
            "push:",
            "branches: [main]",
            "concurrency:",
            "group: rust-fpk-release-main",
            "cancel-in-progress: false",
            "needs: check",
            "needs: [check, web-contract]",
            "needs: [check, web-contract, build]",
            "if: needs.check.outputs.should_release == 'true'",
            "web-contract:",
            "build:",
            "publish:",
            "strategy:",
            "matrix:",
            "arch: x86_64",
            "arch: arm",
            "fpk_arch: x86_64",
            "fpk_arch: arm",
            "target: x86_64-unknown-linux-gnu",
            "target: aarch64-unknown-linux-gnu",
            "npm ci --no-audit --no-fund",
            "npm run verify",
            "should_release",
            "target_tag",
            "--auto",
            "persist-credentials: false",
            "packaging/rust/manifest",
            ".github/scripts/check_release_version.py",
            "递增版本号",
            "./packaging/build_fpk.sh build-rust",
            "--target \"${{ matrix.target }}\"",
            "./packaging/build_fpk.sh build",
            "--profile rust",
            "--scripts packaging/rust/cmd",
            "tests/packaging_ci/check_glibc.py",
            "--max 2.36",
            "tests/packaging_ci/verify_fpk.py",
            "--smoke-start",
            "actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02",
            "actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093",
            "name: fpk-${{ matrix.arch }}",
            "pattern: fpk-*",
            "merge-multiple: true",
            "guangyapan-${VERSION}-x86_64.fpk",
            "guangyapan-${VERSION}-arm.fpk",
            "SHA256SUMS.txt",
            ".github/scripts/extract_release_notes.py",
            "gh release create",
            "--target main",
            "--latest",
            '光鸭网盘 fnOS v${VERSION}',
            "--notes-file release-notes.md",
            "GYP_RUNTIME_VERSION",
        ):
            with self.subTest(needle=needle):
                self.assertIn(needle, workflow)
        # The version/tag guard must fail fast before any build starts.
        self.assertLess(
            workflow.index(".github/scripts/check_release_version.py"),
            workflow.index("./packaging/build_fpk.sh build-rust"),
        )
        for forbidden in (
            "build_fpk.py",
            "v1.2.19",
            "v1.2.18",
            "gh release edit",
            "gh release upload",
            "--clobber",
            "refreshing Rust FPK assets",
            # PR CI 已完整执行的重复检查不得回到 release workflow。
            "npm run format:check",
            "npm run typecheck",
            "npm test",
            "cargo fetch",
            "cargo build",
            "cargo test",
            "rm -rf frontend/dist",
            "rm -r frontend/dist",
            "static_assets::tests",
            "next_assets",
            "legacy_entry",
        ):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, workflow)
        # D70: every checkout step must avoid persisting the write token.
        self.assertEqual(
            workflow.count("persist-credentials: false"),
            workflow.count("actions/checkout@"),
        )
        self.assertGreaterEqual(workflow.count("persist-credentials: false"), 4)

    def test_release_workflow_auto_publishes_on_main_push(self) -> None:
        workflow = (REPO_ROOT / ".github" / "workflows" / "release.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn("push:\n    branches: [main]", workflow)
        self.assertIn(
            "RELEASE_MODE: ${{ github.event_name == 'push' && 'auto' || 'manual' }}",
            workflow,
        )
        # 发布门禁顺序：check 先行，web-contract 仅快速快照校验，build 双架构
        # 矩阵并行，publish 只在全部前置成功后才创建新 Release。
        check_index = workflow.index("  check:")
        web_index = workflow.index("  web-contract:")
        build_index = workflow.index("  build:")
        publish_index = workflow.index("  publish:")
        self.assertLess(check_index, web_index)
        self.assertLess(web_index, build_index)
        self.assertLess(build_index, publish_index)
        self.assertIn("outputs:", workflow)
        self.assertIn("should_release: ${{ steps.guard.outputs.should_release }}", workflow)
        self.assertIn("target_tag: ${{ steps.guard.outputs.target_tag }}", workflow)
        self.assertIn("needs: check", workflow)
        self.assertIn("needs: [check, web-contract]", workflow)
        self.assertIn("needs: [check, web-contract, build]", workflow)
        self.assertIn("if: needs.check.outputs.should_release == 'true'", workflow)

        check_block = workflow[check_index:web_index]
        for forbidden in ("apt-get", "cargo", "build_fpk.sh", "gh release", "npm"):
            with self.subTest(auto_check_forbidden=forbidden):
                self.assertNotIn(forbidden, check_block)
        self.assertIn("timeout-minutes: 10", check_block)
        self.assertIn("persist-credentials: false", check_block)

        web_block = workflow[web_index:build_index]
        for required in (
            "needs: check",
            "if: needs.check.outputs.should_release == 'true'",
            "npm ci --no-audit --no-fund",
            "npm run verify",
            "node-version: '24.16.0'",
            "cache: npm",
            "cache-dependency-path: frontend/package-lock.json",
            "persist-credentials: false",
        ):
            with self.subTest(web_contract_required=required):
                self.assertIn(required, web_block)
        for forbidden in (
            "npm run format:check",
            "npm run typecheck",
            "npm test",
            "cargo",
            "frontend/dist",
            "static_assets",
            "next_assets",
            "legacy_entry",
            "dtolnay/rust-toolchain",
            "build_fpk.sh",
            "gh release",
        ):
            with self.subTest(web_contract_forbidden=forbidden):
                self.assertNotIn(forbidden, web_block)
        self.assertIn("permissions:\n      contents: read", web_block)

        build_block = workflow[build_index:publish_index]
        for required in (
            "needs: [check, web-contract]",
            "if: needs.check.outputs.should_release == 'true'",
            "runs-on: ubuntu-22.04",
            "strategy:",
            "fail-fast: false",
            "matrix:",
            "arch: x86_64",
            "arch: arm",
            "fpk_arch: x86_64",
            "fpk_arch: arm",
            "target: x86_64-unknown-linux-gnu",
            "target: aarch64-unknown-linux-gnu",
            "./packaging/build_fpk.sh build-rust --target \"${{ matrix.target }}\"",
            "--profile rust",
            "--arch \"${{ matrix.fpk_arch }}\"",
            "tests/packaging_ci/check_glibc.py",
            "--max 2.36",
            "tests/packaging_ci/verify_fpk.py",
            "--smoke-start",
            "actions/upload-artifact@ea165f8d65b6e75b540449e92b4886f43607fa02",
            "name: fpk-${{ matrix.arch }}",
            "if-no-files-found: error",
            "permissions:\n      contents: read",
        ):
            with self.subTest(build_required=required):
                self.assertIn(required, build_block)
        for forbidden in (
            "gh release",
            "gh api",
            "SHA256SUMS.txt",
            "extract_release_notes.py",
            "build_fpk.py",
            "npm",
            "setup-node",
        ):
            with self.subTest(build_forbidden=forbidden):
                self.assertNotIn(forbidden, build_block)

        publish_block = workflow[publish_index:]
        for required in (
            "needs: [check, web-contract, build]",
            "if: needs.check.outputs.should_release == 'true'",
            "permissions:\n      contents: write",
            "actions/download-artifact@d3f86a106a0bac45b974a628896c90dbdf5c8093",
            "pattern: fpk-*",
            "merge-multiple: true",
            "dist/guangyapan-${VERSION}-x86_64.fpk",
            "dist/guangyapan-${VERSION}-arm.fpk",
            "SHA256SUMS.txt",
            ".github/scripts/extract_release_notes.py",
            "gh release view",
            "gh release create",
            "禁止覆盖",
            "exit 1",
            "--target main",
            "--latest",
            "--notes-file release-notes.md",
            "persist-credentials: false",
        ):
            with self.subTest(publish_required=required):
                self.assertIn(required, publish_block)
        for forbidden in (
            "gh release edit",
            "gh release upload",
            "gh release delete",
            "--clobber",
            "build_fpk.py",
            "setup-node",
            "dtolnay/rust-toolchain",
            "cargo",
        ):
            with self.subTest(publish_forbidden=forbidden):
                self.assertNotIn(forbidden, publish_block)

    def test_release_guard_script_is_read_only(self) -> None:
        script = (
            REPO_ROOT / ".github" / "scripts" / "check_release_version.py"
        ).read_text(encoding="utf-8")
        for forbidden in (
            "gh release create",
            "gh release edit",
            "gh release upload",
            "gh release delete",
            "--clobber",
        ):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, script)

    def test_release_notes_extractor_returns_1_3_13_section(self) -> None:
        env = dict(os.environ)
        env["PYTHONUTF8"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        result = subprocess.run(
            [
                sys.executable,
                str(REPO_ROOT / ".github" / "scripts" / "extract_release_notes.py"),
                EXPECTED_RUST_VERSION,
            ],
            cwd=str(REPO_ROOT),
            env=env,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        notes = result.stdout
        self.assertTrue(notes.startswith(f"## 光鸭网盘 fnOS 原生适配版 v{EXPECTED_RUST_VERSION}"))
        self.assertIn(f"guangyapan-{EXPECTED_RUST_VERSION}-x86_64.fpk", notes)
        self.assertIn(f"guangyapan-{EXPECTED_RUST_VERSION}-arm.fpk", notes)
        self.assertNotIn("自动构建发布", notes)
        for term in self.BANNED_TERMS:
            self.assertNotIn(term, notes)

    def test_release_workflow_yaml_parses_when_pyyaml_available(self) -> None:
        try:
            import yaml
        except ImportError:
            self.skipTest("PyYAML not installed in this environment")
        with open(REPO_ROOT / ".github" / "workflows" / "release.yml", encoding="utf-8") as handle:
            parsed = yaml.safe_load(handle)
        self.assertIn("jobs", parsed)
        jobs = parsed["jobs"]
        self.assertEqual(
            set(jobs), {"check", "web-contract", "build", "publish"}
        )
        self.assertNotIn("build-and-release", jobs)
        self.assertEqual(parsed["permissions"], {"contents": "read"})
        self.assertEqual(jobs["check"]["permissions"], {"contents": "read"})
        self.assertEqual(jobs["web-contract"]["permissions"], {"contents": "read"})
        self.assertEqual(jobs["build"]["permissions"], {"contents": "read"})
        self.assertEqual(jobs["publish"]["permissions"], {"contents": "write"})
        self.assertEqual(parsed["concurrency"]["group"], "rust-fpk-release-main")
        self.assertFalse(parsed["concurrency"]["cancel-in-progress"])
        triggers = parsed.get("on", parsed.get(True))
        self.assertIn("workflow_dispatch", triggers)
        self.assertEqual(triggers["push"]["branches"], ["main"])
        self.assertEqual(jobs["web-contract"]["needs"], "check")
        self.assertEqual(jobs["build"]["needs"], ["check", "web-contract"])
        self.assertEqual(
            jobs["publish"]["needs"], ["check", "web-contract", "build"]
        )
        for name in ("web-contract", "build", "publish"):
            self.assertIn(
                "needs.check.outputs.should_release", str(jobs[name]["if"])
            )

        # web-contract only runs the fast committed-snapshot check.
        web_steps = jobs["web-contract"]["steps"]
        web_text = str(web_steps)
        self.assertIn("npm ci --no-audit --no-fund", web_text)
        self.assertIn("npm run verify", web_text)
        for forbidden in (
            "npm test",
            "format:check",
            "typecheck",
            "cargo",
            "static_assets",
            "next_assets",
            "legacy_entry",
            "frontend/dist",
        ):
            self.assertNotIn(forbidden, web_text)

        # build is a two-arch matrix in parallel, each leg uploads its FPK.
        build_strategy = jobs["build"]["strategy"]
        self.assertFalse(build_strategy["fail-fast"])
        self.assertEqual(
            build_strategy["matrix"]["include"],
            [
                {
                    "arch": "x86_64",
                    "fpk_arch": "x86_64",
                    "target": "x86_64-unknown-linux-gnu",
                },
                {
                    "arch": "arm",
                    "fpk_arch": "arm",
                    "target": "aarch64-unknown-linux-gnu",
                },
            ],
        )
        build_steps = jobs["build"]["steps"]
        build_text = str(build_steps)
        self.assertIn("./packaging/build_fpk.sh build-rust", build_text)
        self.assertIn("--profile rust", build_text)
        self.assertIn("tests/packaging_ci/check_glibc.py", build_text)
        self.assertIn("tests/packaging_ci/verify_fpk.py", build_text)
        self.assertIn("--smoke-start", build_text)
        upload_steps = [
            step
            for step in build_steps
            if str(step.get("uses", "")).startswith("actions/upload-artifact@")
        ]
        self.assertEqual(len(upload_steps), 1)
        self.assertEqual(upload_steps[0]["with"]["name"], "fpk-${{ matrix.arch }}")
        self.assertEqual(upload_steps[0]["with"]["path"], "dist/*.fpk")
        self.assertEqual(upload_steps[0]["with"]["if-no-files-found"], "error")

        # publish downloads both matrix artifacts and only creates new releases.
        publish_steps = jobs["publish"]["steps"]
        download_steps = [
            step
            for step in publish_steps
            if str(step.get("uses", "")).startswith("actions/download-artifact@")
        ]
        self.assertEqual(len(download_steps), 1)
        self.assertEqual(download_steps[0]["with"]["pattern"], "fpk-*")
        self.assertTrue(download_steps[0]["with"]["merge-multiple"])
        self.assertEqual(download_steps[0]["with"]["path"], "dist")
        publish_text = str(publish_steps)
        self.assertIn("gh release create", publish_text)
        self.assertIn("gh release view", publish_text)
        self.assertIn("禁止覆盖", publish_text)
        for forbidden in ("gh release edit", "gh release upload", "--clobber"):
            self.assertNotIn(forbidden, publish_text)
        for name in ("check", "web-contract", "build", "publish"):
            for step in jobs[name]["steps"]:
                if not str(step.get("uses", "")).startswith("actions/checkout@"):
                    continue
                self.assertIs(step["with"]["persist-credentials"], False)


class ReleaseVersionGuardTests(unittest.TestCase):
    SCRIPT = REPO_ROOT / ".github" / "scripts" / "check_release_version.py"

    def run_guard(self, version: str, releases: str = "", tags: str = "", extra=()):
        with tempfile.TemporaryDirectory(prefix="gyp_release_guard_") as temp_dir:
            manifest = Path(temp_dir) / "manifest"
            manifest.write_text(
                f'appname="guangyapan-rust"\nversion="{version}"\n',
                encoding="utf-8",
            )
            env = dict(os.environ)
            env["PYTHONUTF8"] = "1"
            env["PYTHONIOENCODING"] = "utf-8"
            return subprocess.run(
                [
                    sys.executable,
                    str(self.SCRIPT),
                    "--manifest",
                    str(manifest),
                    "--existing-releases",
                    releases,
                    "--existing-tags",
                    tags,
                    *extra,
                ],
                cwd=str(REPO_ROOT),
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )

    def test_accepts_new_version_higher_than_existing_releases(self) -> None:
        result = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3,v1.3.2,v1.3.1,v1.3.0,v1.2.19,v1.2.18",
            tags="v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3,v1.3.2,v1.3.1,v1.3.0,v1.2.19,v1.2.18",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        output = result.stdout + result.stderr
        self.assertIn("OK:", output)
        self.assertIn(f"v{EXPECTED_RUST_VERSION}", output)
        self.assertIn("v1.3.11", output)

    def test_rejects_existing_release_instead_of_clobbering(self) -> None:
        result = self.run_guard("1.3.0", releases="v1.3.0", tags="v1.3.0")
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("Release v1.3.0 已存在", output)
        self.assertIn("禁止覆盖", output)
        self.assertIn("递增版本号", output)

    def test_rejects_existing_tag_without_release(self) -> None:
        result = self.run_guard("1.3.0", releases="v1.2.19", tags="v1.3.0")
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("Tag v1.3.0 已存在", output)
        self.assertIn("递增版本号", output)

    def test_rejects_version_not_higher_than_latest_release(self) -> None:
        result = self.run_guard(EXPECTED_RUST_VERSION, releases="v1.4.3", tags="v1.4.3")
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("必须高于现有最新发布版本 v1.4.3", output)
        self.assertIn("递增版本号", output)

    def test_rejects_tag_override_that_is_not_the_bumped_manifest_tag(self) -> None:
        result = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.3.11",
            tags="v1.3.11",
            extra=("--tag", "v1.3.11"),
        )
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("不一致", output)
        self.assertIn("递增版本号", output)

    def test_does_not_reject_when_repo_has_no_previous_releases(self) -> None:
        result = self.run_guard("1.3.0", releases="", tags="")
        self.assertEqual(result.returncode, 0, result.stderr)


class AutoReleaseGuardTests(unittest.TestCase):
    """D70: main-push auto mode skips published/stale versions, fails on orphan tags."""

    SCRIPT = REPO_ROOT / ".github" / "scripts" / "check_release_version.py"

    def run_guard(self, version: str, releases: str = "", tags: str = "", extra=("--auto",)):
        with tempfile.TemporaryDirectory(prefix="gyp_release_auto_") as temp_dir:
            manifest = Path(temp_dir) / "manifest"
            manifest.write_text(
                f'appname="guangyapan-rust"\nversion="{version}"\n',
                encoding="utf-8",
            )
            output_file = Path(temp_dir) / "github_output.txt"
            env = dict(os.environ)
            env["PYTHONUTF8"] = "1"
            env["PYTHONIOENCODING"] = "utf-8"
            env["GITHUB_OUTPUT"] = str(output_file)
            result = subprocess.run(
                [
                    sys.executable,
                    str(self.SCRIPT),
                    "--manifest",
                    str(manifest),
                    "--existing-releases",
                    releases,
                    "--existing-tags",
                    tags,
                    *extra,
                ],
                cwd=str(REPO_ROOT),
                env=env,
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            outputs = {}
            if output_file.exists():
                for line in output_file.read_text(encoding="utf-8").splitlines():
                    if "=" in line:
                        key, value = line.split("=", 1)
                        outputs[key.strip()] = value.strip()
            return result, outputs

    def test_auto_publishes_bumped_version_with_new_tag(self) -> None:
        result, outputs = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3,v1.3.2,v1.3.1,v1.3.0,v1.2.19,v1.2.18",
            tags="v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3,v1.3.2,v1.3.1,v1.3.0,v1.2.19,v1.2.18",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("OK:", result.stdout)
        self.assertIn("自动", result.stdout)
        self.assertEqual(outputs.get("should_release"), "true")
        self.assertEqual(outputs.get("target_tag"), f"v{EXPECTED_RUST_VERSION}")
        self.assertEqual(outputs.get("version"), EXPECTED_RUST_VERSION)

    def test_auto_skips_when_target_release_already_exists(self) -> None:
        result, outputs = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases=f"v{EXPECTED_RUST_VERSION},v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3",
            tags=f"v{EXPECTED_RUST_VERSION},v1.3.11,v1.3.10,v1.3.9,v1.3.8,v1.3.7,v1.3.6,v1.3.5,v1.3.4,v1.3.3",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("SKIP:", result.stdout)
        self.assertIn(f"Release v{EXPECTED_RUST_VERSION} 已存在", result.stdout)
        self.assertEqual(outputs.get("should_release"), "false")
        self.assertEqual(outputs.get("target_tag"), f"v{EXPECTED_RUST_VERSION}")

    def test_auto_skips_when_manifest_not_higher_than_latest(self) -> None:
        result, outputs = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.4.3",
            tags="v1.4.3",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("SKIP:", result.stdout)
        self.assertIn("不高于现有最新发布版本 v1.4.3", result.stdout)
        self.assertEqual(outputs.get("should_release"), "false")

    def test_auto_fails_when_tag_exists_without_release(self) -> None:
        result, outputs = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.3.11",
            tags=f"v{EXPECTED_RUST_VERSION},v1.3.11",
        )
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn(f"Tag v{EXPECTED_RUST_VERSION} 已存在但缺少对应", output)
        self.assertIn("人工处理", output)
        self.assertIn("禁止复用或移动", output)
        self.assertNotIn("should_release", outputs)

    def test_auto_still_rejects_tag_override_mismatch(self) -> None:
        result, outputs = self.run_guard(
            EXPECTED_RUST_VERSION,
            releases="v1.3.11",
            tags="v1.3.11",
            extra=("--auto", "--tag", "v1.3.11"),
        )
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("不一致", output)
        self.assertNotIn("should_release", outputs)

    def test_auto_publishes_first_ever_release(self) -> None:
        result, outputs = self.run_guard("1.3.0", releases="", tags="")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(outputs.get("should_release"), "true")
        self.assertEqual(outputs.get("target_tag"), "v1.3.0")


class RustLifecycleContractTests(unittest.TestCase):
    def test_scripts_use_new_appid_and_port_without_touching_legacy(self) -> None:
        scripts = sorted(path for path in RUST_CMD_DIR.iterdir() if path.is_file())
        self.assertEqual(len(scripts), 9)
        legacy_pattern = re.compile(
            r"@(?:appdata|appcenter)/guangyapan(?![A-Za-z0-9_-])"
            r"|/var/apps/guangyapan(?![A-Za-z0-9_-])"
            r"|systemctl stop guangyapan(?![A-Za-z0-9_-])"
        )
        for path in scripts:
            data = path.read_bytes()
            text = data.decode("utf-8")
            with self.subTest(script=path.name):
                self.assertTrue(data.endswith(b"\n"))
                self.assertFalse(data.endswith(b"\n\n"))
                self.assertNotIn(b"\r", data)
                self.assertNotIn("pkill", text)
                self.assertNotIn("fuser", text)
                self.assertNotIn("main.py", text)
                self.assertIsNone(legacy_pattern.search(text))
        main_text = (RUST_CMD_DIR / "main").read_text(encoding="utf-8")
        self.assertIn('APP_PORT="${APP_PORT:-8999}"', main_text)
        self.assertIn('export PORT="${APP_PORT}"', main_text)
        self.assertIn("guangyapan-rust", main_text)
        self.assertIn(
            "/vol*/@appdata/guangyapan-rust", main_text
        )

    def test_lifecycle_scripts_pass_bash_syntax(self) -> None:
        if BASH is None:
            self.skipTest("bash not available")
        for path in sorted(RUST_CMD_DIR.iterdir()):
            if not path.is_file():
                continue
            result = subprocess.run(
                [BASH, "-n", str(path)],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            with self.subTest(script=path.name):
                self.assertEqual(result.returncode, 0, result.stderr)


class CiWiringTests(unittest.TestCase):
    def test_packaging_ci_has_glibc_and_debian12_gates(self) -> None:
        workflow = (REPO_ROOT / ".github" / "workflows" / "packaging-ci.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn("runs-on: ubuntu-22.04", workflow)
        self.assertIn("tests/packaging_ci/check_glibc.py", workflow)
        self.assertIn("--max 2.36", workflow)
        self.assertIn("debian:12", workflow)
        self.assertIn("tests/packaging_ci/debian12_smoke.sh", workflow)
        self.assertIn("packaging/rust/manifest", workflow)
        self.assertIn("test_deploy_compat", workflow)

    def test_d47_packaging_build_injects_manifest_runtime_version(self) -> None:
        workflow = (REPO_ROOT / ".github" / "workflows" / "packaging-ci.yml").read_text(
            encoding="utf-8"
        )
        self.assertIn("GYP_RUNTIME_VERSION", workflow)
        self.assertIn("./packaging/build_fpk.sh build-rust", workflow)
        build_sh = (REPO_ROOT / "packaging" / "build_fpk.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn("GYP_RUNTIME_VERSION", build_sh)
        self.assertIn('rust_manifest="$script_dir/rust/manifest"', build_sh)
        self.assertIn("build-rust", build_sh)
        web_rs = (REPO_ROOT / "src" / "web.rs").read_text(encoding="utf-8")
        self.assertIn('option_env!("GYP_RUNTIME_VERSION")', web_rs)
        self.assertIn('std::env::var("GYP_RUNTIME_VERSION")', web_rs)
        smoke = (REPO_ROOT / "tests" / "packaging_ci" / "debian12_smoke.sh").read_text(
            encoding="utf-8"
        )
        self.assertIn("--version", smoke)
        self.assertIn("GET /api/settings", smoke)
        self.assertIn("版本: $MANIFEST_VERSION", smoke)
        verifier = (REPO_ROOT / "tests" / "packaging_ci" / "verify_fpk.py").read_text(
            encoding="utf-8"
        )
        self.assertIn("expected_version", verifier)
        self.assertIn("/api/settings", verifier)

    def test_apt_tool_install_is_bounded_and_skips_when_tools_exist(self) -> None:
        workflows = (
            ".github/workflows/release.yml",
            ".github/workflows/packaging-ci.yml",
        )
        for rel in workflows:
            text = (REPO_ROOT / rel).read_text(encoding="utf-8")
            with self.subTest(file=rel):
                # D65: no bare/unbounded apt-get invocation may remain.
                bare = re.compile(r"(?m)^\s*(?:if\s+!\s+)?(?:sudo\s+)?apt-get\b")
                self.assertIsNone(bare.search(text), bare.search(text))
                self.assertNotIn("sudo apt-get update -qq", text)
                self.assertNotIn("sudo apt-get install", text)

                # Every apt-get call must be wrapped in sudo timeout <seconds>.
                apt_lines = [
                    line.strip()
                    for line in text.splitlines()
                    if re.match(
                        r"^\s*(?:if\s+!\s+)?sudo\s+timeout\s+\d+s\s+apt-get\b",
                        line,
                    )
                ]
                self.assertGreaterEqual(len(apt_lines), 3, apt_lines)
                self.assertIn("if ! sudo timeout 180s apt-get install", text)
                self.assertIn(
                    'sudo timeout 120s apt-get "${APT_UPDATE_OPTS[@]}" '
                    "update -qq",
                    text,
                )
                for option in (
                    "Acquire::http::Timeout=15",
                    "Acquire::https::Timeout=15",
                    "Acquire::Retries=2",
                    "Acquire::ForceIPv4=true",
                ):
                    self.assertIn(option, text)
                self.assertIn("--no-install-recommends", text)

                # Tools are detected first; existing tools skip apt entirely.
                self.assertIn("command -v", text)
                self.assertIn("require_tool readelf binutils", text)
                self.assertIn("require_tool cmake cmake", text)
                self.assertIn("require_arm64_cross", text)
                self.assertIn("aarch64-linux-gnu-gcc", text)
                self.assertIn("aarch64-linux-gnu-ar", text)
                self.assertIn("gcc-aarch64-linux-gnu", text)
                self.assertIn("libc6-dev-arm64-cross", text)
                self.assertIn("skipping apt-get", text)

                # The install step itself is bounded by timeout-minutes: 10.
                lines = text.splitlines()
                install_block = None
                for index, line in enumerate(lines):
                    if re.match(r"^\s*-\s+name:\s+Install\b", line):
                        indent = len(line) - len(line.lstrip())
                        block = [line]
                        for nxt in lines[index + 1 :]:
                            if (
                                nxt.strip()
                                and len(nxt) - len(nxt.lstrip()) <= indent
                                and nxt.lstrip().startswith("- ")
                            ):
                                break
                            block.append(nxt)
                        install_block = "\n".join(block)
                        break
                if install_block is None:
                    self.fail(f"{rel}: install step not found")
                self.assertIn("timeout-minutes: 10", install_block)

    def test_all_workflows_guard_apt_get_in_bounded_conditional_steps(self) -> None:
        workflows_dir = REPO_ROOT / ".github" / "workflows"
        files = sorted(list(workflows_dir.glob("*.yml")) + list(workflows_dir.glob("*.yaml")))
        self.assertGreaterEqual(len(files), 4)
        apt_workflows = set()
        for path in files:
            rel = path.relative_to(REPO_ROOT).as_posix()
            text = path.read_text(encoding="utf-8")
            steps = workflow_step_blocks(text)
            guarded_lines = 0
            for start_line, block in steps:
                if "apt-get" not in block:
                    continue
                apt_workflows.add(rel)
                with self.subTest(file=rel, step_line=start_line):
                    # D67: the step carrying apt-get must be capped at 10 min.
                    self.assertIn("timeout-minutes: 10", block)
                    # A tool/module probe must run before any install attempt.
                    self.assertTrue(
                        any(token in block for token in APT_GUARD_TOKENS),
                        f"{rel}:{start_line}: apt step has no detection guard",
                    )
                    # Shell-safe strict mode (arrays/quotes under bash -e).
                    self.assertIn("set -euo pipefail", block)
                    # No bare or unbounded apt-get invocation anywhere.
                    self.assertIsNone(
                        BARE_APT_COMMAND.search(block),
                        BARE_APT_COMMAND.search(block),
                    )
                    self.assertNotIn("sudo apt-get update -qq", block)
                    self.assertNotIn("sudo apt-get install", block)
                    install_lines = 0
                    for line in block.splitlines():
                        if not APT_COMMAND_LINE.search(line):
                            continue
                        if "apt-get install" in line:
                            install_lines += 1
                        self.assertRegex(line.strip(), BOUNDED_APT_COMMAND)
                        guarded_lines += 1
                    self.assertGreaterEqual(install_lines, 1)
                    # Install attempts use --no-install-recommends and the
                    # update fallback is bounded with Acquire timeouts.
                    self.assertGreaterEqual(
                        block.count("--no-install-recommends"), install_lines
                    )
                    self.assertIn("update -qq", block)
                    self.assertIn('apt-get "${APT_UPDATE_OPTS[@]}"', block)
                    for option in (
                        "Acquire::http::Timeout=15",
                        "Acquire::https::Timeout=15",
                        "Acquire::Retries=2",
                        "Acquire::ForceIPv4=true",
                    ):
                        self.assertIn(option, block)
                    # Print resolved paths / versions of the required tools.
                    self.assertIn("--version", block)
            if "apt-get" in text:
                self.assertIn(rel, apt_workflows)
                # Every apt-get command in the file must sit inside a guarded
                # step block; a bare step would be picked up by the loop above
                # only if apt-get appears there, so cross-check the count.
                command_lines = sum(
                    1
                    for line in text.splitlines()
                    if APT_COMMAND_LINE.search(line)
                )
                self.assertEqual(
                    command_lines,
                    guarded_lines,
                    f"{rel}: apt-get command outside a guarded step",
                )
        # Guard against silently missing a workflow: exactly the four known
        # workflows may run apt-get, each in a timeout-and-condition protected
        # step.
        self.assertEqual(apt_workflows, WORKFLOWS_WITH_APT)

        rust_ci = (REPO_ROOT / ".github" / "workflows" / "rust-ci.yml").read_text(
            encoding="utf-8"
        )
        for needle in (
            "require_arm64_cross",
            "aarch64-linux-gnu-gcc",
            "aarch64-linux-gnu-ar",
            "gcc-aarch64-linux-gnu",
            "libc6-dev-arm64-cross",
            "require_tool cmake cmake",
            "python3-cryptography",
            "import cryptography",
            "--no-install-recommends",
            "skipping apt-get",
            "timeout-minutes: 10",
        ):
            with self.subTest(workflow="rust-ci.yml", needle=needle):
                self.assertIn(needle, rust_ci)
        self.assertGreaterEqual(rust_ci.count("sudo timeout 180s apt-get install"), 4)

        parity_ci = (
            REPO_ROOT / ".github" / "workflows" / "offline-parity-ci.yml"
        ).read_text(encoding="utf-8")
        for needle in (
            "python3-cryptography",
            "import cryptography",
            "Acquire::ForceIPv4=true",
            "--no-install-recommends",
            "timeout-minutes: 10",
        ):
            with self.subTest(workflow="offline-parity-ci.yml", needle=needle):
                self.assertIn(needle, parity_ci)
        self.assertGreaterEqual(parity_ci.count("sudo timeout 180s apt-get install"), 4)

    def test_deploy_scripts_are_lf_and_parse(self) -> None:
        for rel in (
            "tests/packaging_ci/debian12_smoke.sh",
            "tests/packaging_ci/check_glibc.py",
        ):
            data = (REPO_ROOT / rel).read_bytes()
            self.assertNotIn(b"\r", data, rel)
            self.assertTrue(data.endswith(b"\n"), rel)
        if BASH is not None:
            result = subprocess.run(
                [BASH, "-n", str(REPO_ROOT / "tests/packaging_ci/debian12_smoke.sh")],
                capture_output=True,
                text=True,
                encoding="utf-8",
                errors="replace",
            )
            self.assertEqual(result.returncode, 0, result.stderr)


if __name__ == "__main__":
    unittest.main()
