"""Negative controls and smoke validation for the packaging CI verifier."""

from __future__ import annotations

import struct
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path

from tests.packaging_ci import verify_fpk
from tests.packaging_parity import harness, reference

REPO_ROOT = Path(__file__).resolve().parents[2]
X86_TARGET = "x86_64-unknown-linux-gnu"
ARM_TARGET = "aarch64-unknown-linux-gnu"


def make_fake_elf(path: Path, machine: int) -> Path:
    e_ident = b"\x7fELF" + bytes([2, 1, 1, 0]) + b"\x00" * 8
    header = struct.pack(
        "<HHIQQQIHHHHHH",
        3,  # ET_DYN (PIE)
        machine,
        1,
        0x1000,
        64,
        0,
        0,
        64,
        56,
        1,
        64,
        0,
        0,
    )
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(e_ident + header + b"\x00" * 4096)
    return path


def build_rust_fpk(
    packager: Path,
    arch: str,
    binary: Path,
    out_dir: Path,
) -> Path:
    harness.run_packager(
        [
            "build",
            "--repo",
            str(REPO_ROOT),
            "--profile",
            "rust",
            "--arch",
            arch,
            "--binary",
            str(binary),
            "--scripts",
            str(REPO_ROOT / "packaging" / "rust" / "cmd"),
            "--out-dir",
            str(out_dir),
        ]
    )
    version = harness.read_manifest_version(REPO_ROOT, "rust")
    return Path(out_dir) / f"guangyapan-{version}-{arch}.fpk"


def _app_raw(view: reference.FpkView) -> dict[str, reference.RawEntry]:
    raw: dict[str, reference.RawEntry] = {}
    for name, entry in (view.app or {}).items():
        raw[name] = reference.RawEntry(
            name=name,
            kind=entry.kind,
            mode=entry.mode,
            uid=entry.uid,
            gid=entry.gid,
            uname=entry.uname,
            gname=entry.gname,
            data=(view.app_blobs or {}).get(name, b""),
        )
    return raw


def mutate_fpk(
    src: Path,
    dst: Path,
    *,
    outer_mutator=None,
    app_mutator=None,
) -> Path:
    view = reference.read_fpk(src)
    raw = reference.to_raw(view)
    if app_mutator is not None:
        app_raw = _app_raw(view)
        app_mutator(app_raw)
        meta = raw["app.tgz"]
        raw["app.tgz"] = replace(meta, data=reference.write_tgz(app_raw))
    if outer_mutator is not None:
        outer_mutator(raw)
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(reference.write_fpk(raw))
    return dst


class VerifyFpkTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls._temp = tempfile.TemporaryDirectory(prefix="gyp_verify_fpk_")
        cls.work = Path(cls._temp.name)
        cls.packager = harness.ensure_packager_binary()
        cls.binaries = {
            "x86_64": make_fake_elf(
                cls.work / "bin" / "x86_64" / "guangyapan-rs", 62
            ),
            "arm": make_fake_elf(cls.work / "bin" / "arm" / "guangyapan-rs", 183),
        }
        cls.fpks = {
            "x86_64": build_rust_fpk(
                cls.packager, "x86_64", cls.binaries["x86_64"], cls.work / "x86"
            ),
            "arm": build_rust_fpk(
                cls.packager, "arm", cls.binaries["arm"], cls.work / "arm"
            ),
        }

    @classmethod
    def tearDownClass(cls) -> None:
        cls._temp.cleanup()

    def assert_error(self, errors: list[str], needle: str) -> None:
        self.assertTrue(
            any(needle in error for error in errors),
            f"expected error containing {needle!r}, got {errors!r}",
        )

    def verify_case(
        self,
        arch: str = "x86_64",
        fpk: Path | None = None,
        binary: Path | None = None,
    ) -> tuple[list[str], list[str]]:
        target = X86_TARGET if arch == "x86_64" else ARM_TARGET
        return verify_fpk.verify(
            repo=REPO_ROOT,
            arch=arch,
            target=target,
            fpk=fpk or self.fpks[arch],
            binary=binary or self.binaries[arch],
            smoke_start=False,
        )

    def test_valid_x86_64_package_passes(self) -> None:
        errors, notes = self.verify_case("x86_64")
        self.assertEqual(errors, [])
        self.assertEqual(notes, [])

    def test_valid_arm_package_passes(self) -> None:
        errors, notes = self.verify_case("arm")
        self.assertEqual(errors, [])
        self.assertEqual(notes, [])

    def test_package_filenames_use_production_1_3_12(self) -> None:
        self.assertEqual(
            self.fpks["x86_64"].name, "guangyapan-1.3.13-x86_64.fpk"
        )
        self.assertEqual(self.fpks["arm"].name, "guangyapan-1.3.13-arm.fpk")

    def test_rejects_crlf_in_cmd_script(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "crlf" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "cmd/main",
                replace(
                    raw["cmd/main"],
                    data=raw["cmd/main"].data.replace(b"\n", b"\r\n"),
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "cmd/main: contains CR bytes")

    def test_rejects_wrong_cmd_mode(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "mode" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "cmd/main", replace(raw["cmd/main"], mode=0o644)
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "outer cmd/main: mode expected 0o755")

    def test_rejects_wrong_owner(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "owner" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "icon.png",
                replace(raw["icon.png"], uid=1000, gid=1000, uname="user", gname="user"),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "owner expected 0:0 root:root")

    def test_rejects_manifest_version_mismatch(self) -> None:
        version = harness.read_manifest_version(REPO_ROOT, "rust").encode()
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "manifest" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "manifest",
                replace(raw["manifest"], data=raw["manifest"].data.replace(version, b"9.9.9")),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "value mismatch for version")

    def test_rejects_missing_cmd_main_entrypoint(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "missing-main" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.pop("cmd/main"),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "outer: missing entry: cmd/main")

    def test_rejects_python_tool_command(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "python-call" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "cmd/main",
                replace(
                    raw["cmd/main"],
                    data=raw["cmd/main"].data + b"\npython3 -c pass\n",
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "invokes Python tooling")

    def test_rejects_config_json_in_payload(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "config-leak" / self.fpks["x86_64"].name,
            app_mutator=lambda app: app.__setitem__(
                "config.json",
                reference.RawEntry(
                    name="config.json",
                    kind="file",
                    mode=0o644,
                    uid=0,
                    gid=0,
                    uname="root",
                    gname="root",
                    data=b'{"access_token": "leak"}\n',
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "app.tgz: unexpected entry: config.json")
        self.assert_error(errors, "runtime config.json must never be bundled")

    def test_rejects_wrong_binary_bytes(self) -> None:
        other = make_fake_elf(self.work / "other-bin" / "guangyapan-rs", 62)
        other.write_bytes(other.read_bytes() + b"\x01")
        errors, _ = self.verify_case(binary=other)
        self.assert_error(errors, "payload bytes differ from --binary input")

    def test_rejects_wrong_elf_machine(self) -> None:
        bad_arm = build_rust_fpk(
            self.packager,
            "arm",
            self.binaries["x86_64"],
            self.work / "wrong-arch",
        )
        errors, _ = self.verify_case(
            arch="arm",
            fpk=bad_arm,
            binary=self.binaries["x86_64"],
        )
        self.assert_error(errors, "ELF machine mismatch")

    def test_rejects_wrong_version_filename(self) -> None:
        wrong = self.work / "wrong-name" / "guangyapan-9.9.9-x86_64.fpk"
        wrong.parent.mkdir(parents=True, exist_ok=True)
        wrong.write_bytes(self.fpks["x86_64"].read_bytes())
        errors, _ = self.verify_case(fpk=wrong)
        self.assert_error(errors, "FPK filename mismatch")

    def test_rejects_flattened_rust_ui_icon(self) -> None:
        icon_bytes = (REPO_ROOT / "icon.png").read_bytes()

        def mutate_ui(app: dict[str, reference.RawEntry]) -> None:
            entry = app["ui/images/16.png"]
            app["ui/images/16.png"] = replace(entry, data=icon_bytes)

        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "flattened-icon" / self.fpks["x86_64"].name,
            app_mutator=mutate_ui,
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "ui/images/16.png: bytes differ from canonical 16px icon")

    def test_rejects_non_official_special_ui_icon(self) -> None:
        sized_16 = (REPO_ROOT / "guangyapan" / "icon-16.png").read_bytes()

        def mutate_ui(app: dict[str, reference.RawEntry]) -> None:
            entry = app["ui/images/icon_{0}.png"]
            app["ui/images/icon_{0}.png"] = replace(entry, data=sized_16)

        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "special-icon" / self.fpks["x86_64"].name,
            app_mutator=mutate_ui,
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(
            errors, "ui/images/icon_{0}.png: bytes differ from repo icon.png"
        )

    def test_rejects_legacy_appid_in_rust_manifest(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "legacy-appid" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "manifest",
                replace(
                    raw["manifest"],
                    data=raw["manifest"].data.replace(
                        b'appname="guangyapan-rust"', b'appname="guangyapan"'
                    ),
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "must not reuse legacy guangyapan appid")

    def test_rejects_legacy_service_port_in_rust_manifest(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "legacy-port" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "manifest",
                replace(
                    raw["manifest"],
                    data=raw["manifest"].data.replace(
                        b'service_port="8999"', b'service_port="8998"'
                    ),
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "service_port must differ from legacy 8998")

    def test_rejects_ui_config_port_mismatch(self) -> None:
        def mutate_ui(app: dict[str, reference.RawEntry]) -> None:
            entry = app["ui/config"]
            app["ui/config"] = replace(
                entry,
                data=entry.data.replace(b'"port": "8999"', b'"port": "8998"'),
            )

        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "ui-port" / self.fpks["x86_64"].name,
            app_mutator=mutate_ui,
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "port mismatch with rust manifest")

    def test_rejects_cmd_main_port_mismatch(self) -> None:
        mutated = mutate_fpk(
            self.fpks["x86_64"],
            self.work / "cmd-port" / self.fpks["x86_64"].name,
            outer_mutator=lambda raw: raw.__setitem__(
                "cmd/main",
                replace(
                    raw["cmd/main"],
                    data=raw["cmd/main"].data.replace(
                        b'APP_PORT="${APP_PORT:-8999}"', b"APP_PORT=8998"
                    ),
                ),
            ),
        )
        errors, _ = self.verify_case(fpk=mutated)
        self.assert_error(errors, "default APP_PORT does not match manifest service_port")


if __name__ == "__main__":
    unittest.main()
