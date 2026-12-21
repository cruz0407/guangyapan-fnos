# B12 P1 打包器独立复核报告

## 1. 基线与环境

- HEAD: `28fd2450873bd812c39012764941d3c5e2fff754`
- origin/main: `28fd2450873bd812c39012764941d3c5e2fff754` (期望 `d031a8f`)
- 封存旧版: `a422a06` (git archive 物化)
- 仓库 manifest version: `1.2.19`
- 环境: Windows-11-10.0.26300-SP0; Python 3.12.10; cargo 1.97.1 (c980f4866 2026-06-30); rustc 1.97.1 (8bab26f4f 2026-07-14); gzip gzip 1.14; GNU bash, version 5.3.9(1)-release (x86_64-pc-cygwin); node=v24.16.0

## 2. 复现命令

```sh
git fetch origin && git rev-parse origin/main   # 期望 d031a8fb4da53e398544ae67c5e138ee4c960694
python -m tests.packaging_audit.run_audit --report tests/packaging_audit/AUDIT_REPORT.md
python -m unittest tests.packaging_audit.test_packaging_audit -v
```

## 3. 隔离差分（旧版 build_fpk.py vs 新版 legacy-python profile）

| 架构 | 结果 | 外层条目 | 内层条目 | manifest 字段 | manifest 字节一致 | 外层顺序一致 | 内层顺序一致 | FPK SHA-256 (new) |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| x86_64 | PASS | 18 | 49 | 20 | True | True | False | `ec79d618ad2bbe7358fc64b86afc9421a1ee7ea2021c58ee026ee359a7de73eb` |
| arm | PASS | 18 | 49 | 20 | True | True | False | `08e5471b5adb199247badf64e40c7185eb3a6b27780e46b12217bb2582729446` |

- 时间归一: 新版全部条目 mtime=[0]; 旧版非零 mtime 条目数=64; 新版外层 gzip mtime=0。
- 可复现性: 新版两次构建一致=True; 旧版两次构建一致=False。
- 包体积: 旧版 FPK 1067146 B / app.tgz 1324609 B; 新版 FPK 2128567 B / app.tgz 2004653 B（stored-block gzip）。

## 4. 差异摘要（逐项记录）

- 外层 tar 条目顺序与旧版一致（18/18）；内层 app.tgz 条目顺序与旧版不一致（BTreeMap 全路径排序 vs 旧版 os.walk 根文件先于子目录），条目集合/类型/权限/属主/大小/内容 SHA-256 全部一致。
- mtime：新版所有条目固定 0、外层 gzip mtime=0；旧版 64 个条目带文件系统 mtime，旧版重复构建 SHA 不一致，新版可复现。
- 包体积：新版 gzip 使用 stored block，FPK/app.tgz 约为旧版 2 倍（见上表）。
- Rust 生命周期脚本 9 个文件已由 P1 修复补齐末尾单个 LF；审计已断言 single-LF/无 CR/无 pkill/fuser/pgrep -f，并按新安全契约核查 pidfile+/proc exe/argv 精确匹配与 legacy 路径保留。
- 新版 manifest 严格要求仓库 manifest 存在且字段齐全；旧版硬编码可绕过缺失 manifest/service_port 构建（新版更严格）。

## 5. manifest 字段与输出路径

- 字段顺序: `['appname', 'version', 'desc', 'arch', 'platform', 'maintainer', 'maintainer_url', 'distributor', 'distributor_url', 'display_name', 'desktop_uidir', 'desktop_applaunchname', 'service_port', 'source', 'reloadui', 'install_type', 'checkport', 'micro_app', 'disable_authorization_path', 'changelog']`
- 关键值: version='1.2.19', platform='x86', arch='x86_64', service_port='8998', changelog='[X86_64 架构] 1.2.19: 新增通用联动下载接口（默认关闭，独立令牌与目录白名单，供'...
- 输出路径: `--arch all` -> ['guangyapan-1.2.19-arm.fpk', 'guangyapan-1.2.19-x86_64.fpk']; 默认 out-dir -> ['guangyapan-1.2.19-x86_64.fpk']; nested out-dir 创建=True; ok=True

## 6. 换行归一 / 配置隔离 / Rust profile

- CRLF 输入夹具 (cmd/main, cmd/install_callback, ui/config, guangyapan/ratelimit.py, guangyapan/client.py, config.example.json, manifest): ok=True; 输出 CR 泄漏=[]
- 独立 CR 输入(仅 \r): ok=True; 旧=b'#!/bin/bash\necho cr-only\n'; 新=b'#!/bin/bash\necho cr-only\n'
- config.json 隔离: ok=True; 泄漏=[]; config.json 条目数=0
- Rust profile x86_64: PASS; 外层 18 / 载荷 32 / ui/images 27 项; errors=[]
- Rust profile arm: PASS; 外层 18 / 载荷 32 / ui/images 27 项; errors=[]

## 7. 生命周期脚本约定

- legacy_profile: PASS; 检查项 20 项; bash -n 通过 9/9; errors=[]
- rust_profile: PASS; 检查项 45 项; bash -n 通过 9/9; errors=[]
- 生命周期行为测试 (staged packaged cmd/*): ok=True; PASS 断言 51 项 / FAIL 0 项; skipped=False; fails=[]
- 生命周期注错/还原: 合计 10 项，命中 10 项；还原检查 10 项，还原通过 10 项

## 8. Python 缺失场景

- 打包器源码文件 5 个，进程派生标记=[]; build_fpk.sh python 标记=[]
- 二进制以空 PATH 构建: {'ok': True, 'exit_code': 0, 'stdout_tail': ['fpk-packager: profile=legacy-python arch=x86_64 version=1.2.19 payload_entries=49 outer_entries=18 app_tgz_bytes=2004653 fpk_bytes=2128567 -> <TMP>\\no_py_out\\guangyapan-1.2.19-x86_64.fpk'], 'stderr_tail': [], 'sha_matches_baseline': True}
- build_fpk.sh 在 PATH 中无 python/python3/pip 下构建: {'ok': True, 'python_resolvable': False, 'stdlib_build_rc': 0, 'output_sha_matches': True, 'path_entries': 4, 'stderr_tail': ['Compiling fpk-packager v0.1.0 (<TMP>\\sh_bundle\\packaging\\fpk-packager)', '    Finished `release` profile [optimized] target(s) in 2.06s']}

## 9. 旧版行为差异（兼容性观察）

- repo_manifest_missing: 旧版 rc=0, 新版 rc=2, 新版错误提及 manifest=True
- repo_manifest_missing_service_port: 旧版 rc=0, 新版 rc=2, 新版错误提及 manifest=True

## 10. 独立负对照（注错命中 / 还原）

- 合计 38 项，命中 38 项；可还原检查 23 项，还原通过 23 项；基线自检=True，基线 SHA 未变=True

| 类别 | 总数 | 命中 | 还原检查 | 还原通过 |
| --- | --- | --- | --- | --- |
| truncation | 6 | 6 | 0 | 0 |
| missing_entry | 5 | 5 | 5 | 5 |
| missing_input | 8 | 8 | 0 | 0 |
| mode_or_owner | 7 | 7 | 7 | 7 |
| manifest | 8 | 8 | 7 | 7 |
| crlf | 4 | 4 | 4 | 4 |

| 用例 | 类别 | 命中 | 期望 | 还原 |
| --- | --- | --- | --- | --- |
| truncated_fpk_half | truncation | CAUGHT | ArchiveError | None |
| truncated_fpk_trailer_missing | truncation | CAUGHT | ArchiveError | None |
| truncated_inner_app_tgz | truncation | CAUGHT | ArchiveError | None |
| missing_tar_end_of_archive_blocks | truncation | CAUGHT | ArchiveError | None |
| corrupt_tar_header_checksum | truncation | CAUGHT | ArchiveError | None |
| trailing_garbage_after_end_blocks | truncation | CAUGHT | ArchiveError | None |
| missing_outer_entry:cmd/upgrade_init | missing_entry | CAUGHT | missing entry: cmd/upgrade_init | True |
| missing_outer_entry:config/privilege | missing_entry | CAUGHT | missing entry: config/privilege | True |
| missing_outer_entry:icon.png | missing_entry | CAUGHT | missing entry: icon.png | True |
| missing_app_entry:ui/images/16.png | missing_entry | CAUGHT | missing entry: ui/images/16.png | True |
| missing_app_entry:guangyapan/web_server.py | missing_entry | CAUGHT | missing entry: guangyapan/web_server.py | True |
| outer_cmd_main_mode_0644 | mode_or_owner | CAUGHT | mode mismatch for cmd/main | True |
| outer_cmd_dir_mode_0700 | mode_or_owner | CAUGHT | mode mismatch for cmd | True |
| outer_app_tgz_mode_0755 | mode_or_owner | CAUGHT | mode mismatch for app.tgz | True |
| inner_client_py_mode_0644 | mode_or_owner | CAUGHT | mode mismatch for guangyapan/client.py | True |
| inner_ui_image_mode_0600 | mode_or_owner | CAUGHT | mode mismatch for ui/images/icon.png | True |
| outer_icon_owner_1000 | mode_or_owner | CAUGHT | owner mismatch for icon.png | True |
| outer_manifest_mode_0755 | mode_or_owner | CAUGHT | mode mismatch for manifest | True |
| manifest_wrong_version | manifest | CAUGHT | version mismatch | True |
| manifest_wrong_platform | manifest | CAUGHT | platform mismatch | True |
| manifest_missing_service_port | manifest | CAUGHT | field order mismatch | True |
| manifest_crlf | manifest | CAUGHT | manifest contains CR | True |
| manifest_changelog_prefix | manifest | CAUGHT | changelog missing prefix | True |
| manifest_duplicate_field | manifest | CAUGHT | duplicate field | True |
| manifest_field_order_swapped | manifest | CAUGHT | manifest bytes differ | True |
| manifest_validator_catches_order_swap | manifest | CAUGHT | field order mismatch | None |
| crlf_in_app_ui_config | crlf | CAUGHT | contains CR | True |
| crlf_in_outer_cmd_main | crlf | CAUGHT | contains CR | True |
| crlf_in_app_config_example | crlf | CAUGHT | contains CR | True |
| crlf_in_app_client_py | crlf | CAUGHT | contains CR | True |
| input_missing_ui_config | missing_input | CAUGHT | ['ui/config'] | None |
| input_missing_web_server_py | missing_input | CAUGHT | ['web_server.py', 'missing legacy payload source'] | None |
| input_missing_icon | missing_input | CAUGHT | ['icon'] | None |
| input_missing_cmd_dir | missing_input | CAUGHT | ['cmd'] | None |
| input_missing_repo_manifest | missing_input | CAUGHT | ['manifest'] | None |
| rust_profile_missing_binary_flag | missing_input | CAUGHT | ['--binary'] | None |
| rust_profile_missing_binary_path | missing_input | CAUGHT | ['missing rust build artifact', 'no-such-guangyapan-rs'] | None |
| rust_profile_missing_scripts_dir | missing_input | CAUGHT | ['missing cmd directory', 'cmd'] | None |

### 生命周期注错/还原明细

| 用例 | 类别 | 命中 | 期望 | 还原 |
| --- | --- | --- | --- | --- |
| lifecycle_inject_pkill_main | lifecycle_static | CAUGHT | ['broadcast', 'pkill'] | True |
| lifecycle_inject_fuser_uninstall | lifecycle_static | CAUGHT | ['fuser', 'broadcast'] | True |
| lifecycle_strip_trailing_lf | lifecycle_static | CAUGHT | ['single LF'] | True |
| lifecycle_weaken_exact_exe_equality | lifecycle_static | CAUGHT | ['exact exe equality'] | True |
| lifecycle_drop_legacy_target_path | lifecycle_static | CAUGHT | ['legacy TARGET main.py'] | True |
| lifecycle_skip_pidfile_validation | lifecycle_static | CAUGHT | ['pidfile validated'] | True |
| lifecycle_remove_self_guard | lifecycle_static | CAUGHT | ['excludes own pid'] | True |
| lifecycle_loosen_argv_index | lifecycle_static | CAUGHT | ['argv[1]'] | True |
| lifecycle_reintroduce_pgrep_f | lifecycle_static | CAUGHT | ['pgrep -f'] | True |
| lifecycle_behavior_loose_substring_match | lifecycle_behavior | CAUGHT | ['decoy', 'FAIL'] | True |

## 11. 未验证项

- Windows host only: no Linux/fnOS execution of cmd/* (install/upgrade/uninstall, TRIM_* paths, useradd, fuser, pkill, chown, systemctl, bash /dev/tcp probe).
- No Linux ELF or aarch64 cross build of guangyapan-rs; rust profile payload uses a synthetic ELF-magic stand-in binary, while lifecycle behavior uses a mock listener + copied host executable under Git Bash /proc, not a real fnOS/Linux ELF service.
- Python absence was simulated by removing Python from PATH (runtime binary and build_fpk.sh); the host still has Python installed and build_fpk.sh still requires cargo/rustc.
- Legacy os.walk entry ordering is filesystem dependent; outer order equality was observed on this Windows NTFS fixture only, not on Linux ext4/btrfs.
- fnOS application center behaviour (signed package confirmation, 10236 update flow, micro-app desktop launch) not exercised.
- gzip uses stored (uncompressed) DEFLATE blocks in the new tool; size/performance and large-file memory behaviour not validated as production-equivalent.
- Legacy verify_frontend_javascript() node gate is absent from the new packager; old CLI run exercised node here, new tool did not.

## 12. 分母汇总

```json
{
  "parity_ok": true,
  "outer_entries": {
    "x86_64": 18,
    "arm": 18
  },
  "app_entries_legacy": {
    "x86_64": 49,
    "arm": 49
  },
  "manifest_fields": {
    "x86_64": 20,
    "arm": 20
  },
  "manifest_byte_equal_to_legacy": {
    "x86_64": true,
    "arm": true
  },
  "inner_order_equal_to_legacy": false,
  "outer_order_equal_to_legacy": true,
  "new_mtimes": [
    0
  ],
  "old_nonzero_mtime_entries": 64,
  "crlf_inputs_ok": true,
  "cr_only_inputs_ok": true,
  "config_isolation_ok": true,
  "rust_profile_ok": true,
  "rust_payload_entries": 32,
  "lifecycle_ok": true,
  "lifecycle_check_count": 65,
  "lifecycle_behavior_ok": true,
  "lifecycle_behavior_pass_count": 51,
  "lifecycle_negative_controls_total": 10,
  "lifecycle_negative_controls_caught": 10,
  "lifecycle_restore_checked": 10,
  "lifecycle_restored_ok": 10,
  "no_python_ok": true,
  "output_paths_ok": true,
  "negative_controls_total": 38,
  "negative_controls_caught": 38,
  "restore_checked": 23,
  "restored_ok": 23
}
```

**总判定: PASS**
