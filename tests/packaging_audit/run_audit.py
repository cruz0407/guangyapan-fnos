"""CLI entry point for the B12 independent packaging audit.

Usage:
    python -m tests.packaging_audit.run_audit [--report AUDIT_REPORT.md] [--json audit.json]

Everything runs in a temporary directory; the report replaces temp/repo/home
paths with <TMP>/<REPO>/<HOME> placeholders.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path
from typing import Any

from . import audit


def render_markdown(report: dict[str, Any]) -> str:
    s = report.get("summary", {})
    b = report.get("baseline", {})
    env = report.get("environment", {})
    lines: list[str] = []
    add = lines.append
    add("# B12 P1 打包器独立复核报告")
    add("")
    add("## 1. 基线与环境")
    add("")
    add(f"- HEAD: `{b.get('head')}`")
    add(f"- origin/main: `{b.get('origin_main')}` (期望 `{b.get('expected_main_ref')}`)")
    add(f"- 封存旧版: `{b.get('sealed_old_ref')}` (git archive 物化)")
    add(f"- 仓库 manifest version: `{b.get('repo_version')}`")
    add(
        f"- 环境: {env.get('platform')}; Python {env.get('python')}; "
        f"{env.get('cargo')}; {env.get('rustc')}; gzip {env.get('gzip')}; "
        f"{env.get('bash')}; node={env.get('node')}"
    )
    add("")
    add("## 2. 复现命令")
    add("")
    add("```sh")
    add("git fetch origin && git rev-parse origin/main   # 期望 d031a8fb4da53e398544ae67c5e138ee4c960694")
    add("python -m tests.packaging_audit.run_audit --report tests/packaging_audit/AUDIT_REPORT.md")
    add("python -m unittest tests.packaging_audit.test_packaging_audit -v")
    add("```")
    add("")
    add("## 3. 隔离差分（旧版 build_fpk.py vs 新版 legacy-python profile）")
    add("")
    add("| 架构 | 结果 | 外层条目 | 内层条目 | manifest 字段 | manifest 字节一致 | 外层顺序一致 | 内层顺序一致 | FPK SHA-256 (new) |")
    add("| --- | --- | --- | --- | --- | --- | --- | --- | --- |")
    for arch in ("x86_64", "arm"):
        pair = report.get("parity", {}).get(arch, {})
        structure = pair.get("structure", {})
        manifest = pair.get("manifest", {})
        build = pair.get("build", {})
        add(
            f"| {arch} | {'PASS' if pair.get('ok') else 'FAIL'} | "
            f"{structure.get('outer_entries')} | {structure.get('app_entries')} | "
            f"{manifest.get('check', {}).get('field_count')} | "
            f"{manifest.get('bytes_equal')} | {structure.get('outer_order_equal')} | "
            f"{structure.get('app_order_equal')} | `{build.get('new_fpk_sha256')}` |"
        )
    add("")
    for arch in ("x86_64", "arm"):
        pair = report.get("parity", {}).get(arch, {})
        if pair.get("errors"):
            add(f"- {arch} 差异: `{pair['errors'][:5]}`")
    structure = report.get("parity", {}).get("x86_64", {}).get("structure", {})
    add(
        f"- 时间归一: 新版全部条目 mtime={structure.get('new_mtimes')}; "
        f"旧版非零 mtime 条目数={structure.get('old_nonzero_mtime_entries')}; "
        f"新版外层 gzip mtime={structure.get('new_gzip_mtime')}。"
    )
    add(
        f"- 可复现性: 新版两次构建一致={report.get('determinism', {}).get('new_repeatable')}; "
        f"旧版两次构建一致={report.get('determinism', {}).get('old_repeatable')}。"
    )
    add(
        f"- 包体积: 旧版 FPK {structure.get('old_fpk_bytes')} B / app.tgz "
        f"{structure.get('old_app_tgz_bytes')} B; 新版 FPK "
        f"{structure.get('new_fpk_bytes')} B / app.tgz "
        f"{structure.get('new_app_tgz_bytes')} B（stored-block gzip）。"
    )
    add("")
    add("## 4. 差异摘要（逐项记录）")
    add("")
    add("- 外层 tar 条目顺序与旧版一致（18/18）；内层 app.tgz 条目顺序与旧版不一致（BTreeMap 全路径排序 vs 旧版 os.walk 根文件先于子目录），条目集合/类型/权限/属主/大小/内容 SHA-256 全部一致。")
    add("- mtime：新版所有条目固定 0、外层 gzip mtime=0；旧版 64 个条目带文件系统 mtime，旧版重复构建 SHA 不一致，新版可复现。")
    add("- 包体积：新版 gzip 使用 stored block，FPK/app.tgz 约为旧版 2 倍（见上表）。")
    add("- Rust 生命周期脚本 9 个文件已由 P1 修复补齐末尾单个 LF；审计已断言 single-LF/无 CR/无 pkill/fuser/pgrep -f，并按新安全契约核查 pidfile+/proc exe/argv 精确匹配与 legacy 路径保留。")
    add("- 新版 manifest 严格要求仓库 manifest 存在且字段齐全；旧版硬编码可绕过缺失 manifest/service_port 构建（新版更严格）。")
    add("")
    add("## 5. manifest 字段与输出路径")
    add("")
    mfields = (
        report.get("parity", {})
        .get("x86_64", {})
        .get("manifest", {})
        .get("check", {})
        .get("fields", {})
    )
    if mfields:
        add(f"- 字段顺序: `{list(mfields.keys())}`")
        add(
            f"- 关键值: version={mfields.get('version')!r}, platform={mfields.get('platform')!r}, "
            f"arch={mfields.get('arch')!r}, service_port={mfields.get('service_port')!r}, "
            f"changelog={mfields.get('changelog', '')[:48]!r}..."
        )
    op = report.get("output_paths", {})
    add(
        f"- 输出路径: `--arch all` -> {op.get('arch_all_names')}; "
        f"默认 out-dir -> {op.get('default_out_dir_files')}; nested out-dir "
        f"创建={op.get('nested_out_dir_created')}; ok={op.get('ok')}"
    )
    add("")
    add("## 6. 换行归一 / 配置隔离 / Rust profile")
    add("")
    crlf = report.get("crlf_inputs", {})
    add(
        f"- CRLF 输入夹具 ({', '.join(crlf.get('converted_inputs', []))}): "
        f"ok={crlf.get('ok')}; 输出 CR 泄漏={crlf.get('cr_leaks')}"
    )
    cr = report.get("cr_only_inputs", {})
    add(
        f"- 独立 CR 输入(仅 \\r): ok={cr.get('ok')}; 旧={cr.get('old_cmd_config_init_repr')}; "
        f"新={cr.get('new_cmd_config_init_repr')}"
    )
    ci = report.get("config_isolation", {})
    add(
        f"- config.json 隔离: ok={ci.get('ok')}; 泄漏={ci.get('leaks')}; "
        f"config.json 条目数={ci.get('config_json_entry_count')}"
    )
    rp = report.get("rust_profile", {})
    for arch, entry in rp.get("arches", {}).items():
        add(
            f"- Rust profile {arch}: {'PASS' if entry.get('ok') else 'FAIL'}; "
            f"外层 {entry.get('outer_entries')} / 载荷 {entry.get('app_entries')} / "
            f"ui/images {entry.get('ui_images')} 项; errors={entry.get('errors')}"
        )
    add("")
    add("## 7. 生命周期脚本约定")
    add("")
    lc = report.get("lifecycle", {})
    for label in ("legacy_profile", "rust_profile"):
        block = lc.get(label, {})
        add(
            f"- {label}: {'PASS' if block.get('ok') else 'FAIL'}; "
            f"检查项 {block.get('check_count')} 项; "
            f"bash -n 通过 {sum(1 for v in block.get('bash_syntax', {}).values() if v)}/"
            f"{len(block.get('bash_syntax', {}))}; errors={block.get('errors')}"
        )
    warnings = lc.get("rust_profile", {}).get("warnings", [])
    if warnings:
        add(f"- 观察项(非失败): {warnings[:4]}")
    beh = lc.get("behavior", {})
    add(
        f"- 生命周期行为测试 (staged packaged cmd/*): ok={beh.get('ok')}; "
        f"PASS 断言 {beh.get('pass_count')} 项 / FAIL {beh.get('fail_count')} 项; "
        f"skipped={beh.get('skipped')}; fails={beh.get('fail_lines')}"
    )
    lnc = report.get("lifecycle_negative_controls", {})
    add(
        f"- 生命周期注错/还原: 合计 {lnc.get('total')} 项，命中 {lnc.get('caught')} 项；"
        f"还原检查 {lnc.get('restore_checked')} 项，还原通过 {lnc.get('restored_ok')} 项"
    )
    add("")
    add("## 8. Python 缺失场景")
    add("")
    np = report.get("no_python", {})
    add(
        f"- 打包器源码文件 {np.get('packager_source_files')} 个，进程派生标记="
        f"{np.get('process_spawn_markers')}; build_fpk.sh python 标记="
        f"{np.get('build_fpk_sh_python_markers')}"
    )
    add(
        f"- 二进制以空 PATH 构建: {np.get('runtime_empty_path')}"
    )
    add(
        f"- build_fpk.sh 在 PATH 中无 python/python3/pip 下构建: "
        f"{np.get('build_fpk_sh_without_python_in_path')}"
    )
    add("")
    add("## 9. 旧版行为差异（兼容性观察）")
    add("")
    for item in report.get("compat_observations", []):
        add(
            f"- {item.get('case')}: 旧版 rc={item.get('old_rc')}, "
            f"新版 rc={item.get('new_rc')}, 新版错误提及 manifest="
            f"{item.get('new_error_mentions_manifest')}"
        )
    add("")
    add("## 10. 独立负对照（注错命中 / 还原）")
    add("")
    nc = report.get("negative_controls", {})
    add(
        f"- 合计 {nc.get('total')} 项，命中 {nc.get('caught')} 项；"
        f"可还原检查 {nc.get('restore_checked')} 项，还原通过 {nc.get('restored_ok')} 项；"
        f"基线自检={nc.get('baseline_self_ok')}，基线 SHA 未变={nc.get('baseline_sha_unchanged')}"
    )
    add("")
    add("| 类别 | 总数 | 命中 | 还原检查 | 还原通过 |")
    add("| --- | --- | --- | --- | --- |")
    for cat, summary in nc.get("by_category", {}).items():
        add(
            f"| {cat} | {summary.get('total')} | {summary.get('caught')} | "
            f"{summary.get('restore_checked')} | {summary.get('restored_ok')} |"
        )
    add("")
    add("| 用例 | 类别 | 命中 | 期望 | 还原 |")
    add("| --- | --- | --- | --- | --- |")
    for case in nc.get("cases", []):
        add(
            f"| {case.get('name')} | {case.get('category')} | "
            f"{'CAUGHT' if case.get('caught') else 'MISS'} | "
            f"{case.get('expected')} | {case.get('restored_ok')} |"
        )
    add("")
    add("### 生命周期注错/还原明细")
    add("")
    add("| 用例 | 类别 | 命中 | 期望 | 还原 |")
    add("| --- | --- | --- | --- | --- |")
    for case in lnc.get("cases", []):
        add(
            f"| {case.get('name')} | {case.get('category')} | "
            f"{'CAUGHT' if case.get('caught') else 'MISS'} | "
            f"{case.get('expected')} | {case.get('restored_ok')} |"
        )
    add("")
    add("## 11. 未验证项")
    add("")
    for item in report.get("unverified", []):
        add(f"- {item}")
    add("")
    add("## 12. 分母汇总")
    add("")
    add("```json")
    add(json.dumps(s, ensure_ascii=False, indent=2))
    add("```")
    add("")
    add(f"**总判定: {'PASS' if report.get('ok') else 'FAIL'}**")
    add("")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--report", help="Write markdown report to this path")
    parser.add_argument("--json", help="Write full JSON report to this path")
    parser.add_argument("--quiet", action="store_true", help="Only print summary JSON")
    args = parser.parse_args(argv)

    report = audit.run_audit()
    markdown = render_markdown(report)
    if args.report:
        Path(args.report).write_text(markdown, encoding="utf-8", newline="\n")
    if args.json:
        Path(args.json).write_text(
            json.dumps(report, ensure_ascii=False, indent=2) + "\n",
            encoding="utf-8",
        )
    if args.quiet:
        print(json.dumps(report.get("summary", {}), ensure_ascii=False, indent=2))
    else:
        print(markdown)
    return 0 if report.get("ok") else 1


if __name__ == "__main__":
    sys.exit(main())
