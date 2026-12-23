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
EXPECTED_RUST_VERSION = "1.3.2"
EXPECTED_LEGACY_APPID = "guangyapan"
EXPECTED_LEGACY_PORT = "8998"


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
        self.assertTrue(rust["changelog"].startswith("1.3.2:"))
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

    def test_manifest_and_desktop_entry_are_production_1_3_2(self) -> None:
        rust = parse_fields(RUST_MANIFEST)
        self.assertEqual(rust["version"], "1.3.2")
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
            "packaging/rust/manifest",
            ".github/scripts/check_release_version.py",
            "递增版本号",
            "./packaging/build_fpk.sh build-rust",
            "x86_64-unknown-linux-gnu",
            "aarch64-unknown-linux-gnu",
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
            "push:",
            "gh release edit",
            "gh release upload",
            "--clobber",
            "refreshing Rust FPK assets",
        ):
            with self.subTest(forbidden=forbidden):
                self.assertNotIn(forbidden, workflow)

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

    def test_release_notes_extractor_returns_1_3_2_section(self) -> None:
        env = dict(os.environ)
        env["PYTHONUTF8"] = "1"
        env["PYTHONIOENCODING"] = "utf-8"
        result = subprocess.run(
            [
                sys.executable,
                str(REPO_ROOT / ".github" / "scripts" / "extract_release_notes.py"),
                "1.3.2",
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
        self.assertTrue(notes.startswith("## 光鸭网盘 fnOS 原生适配版 v1.3.2"))
        self.assertIn("guangyapan-1.3.2-x86_64.fpk", notes)
        self.assertIn("guangyapan-1.3.2-arm.fpk", notes)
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
        self.assertIn("build-and-release", parsed["jobs"])
        triggers = parsed.get("on", parsed.get(True))
        self.assertIn("workflow_dispatch", triggers)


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
            "1.3.2",
            releases="v1.3.1,v1.3.0,v1.2.19,v1.2.18",
            tags="v1.3.1,v1.3.0,v1.2.19,v1.2.18",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        output = result.stdout + result.stderr
        self.assertIn("OK:", output)
        self.assertIn("v1.3.2", output)
        self.assertIn("v1.3.1", output)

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
        result = self.run_guard("1.3.2", releases="v1.3.3", tags="v1.3.3")
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("必须高于现有最新发布版本 v1.3.3", output)
        self.assertIn("递增版本号", output)

    def test_rejects_tag_override_that_is_not_the_bumped_manifest_tag(self) -> None:
        result = self.run_guard(
            "1.3.2",
            releases="v1.3.1",
            tags="v1.3.1",
            extra=("--tag", "v1.3.1"),
        )
        self.assertNotEqual(result.returncode, 0)
        output = result.stdout + result.stderr
        self.assertIn("不一致", output)
        self.assertIn("递增版本号", output)

    def test_does_not_reject_when_repo_has_no_previous_releases(self) -> None:
        result = self.run_guard("1.3.0", releases="", tags="")
        self.assertEqual(result.returncode, 0, result.stderr)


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
