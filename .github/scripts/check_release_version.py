#!/usr/bin/env python3
"""Read-only guard for GitHub Releases: a published version is immutable.

Every formal release must bump ``packaging/rust/manifest`` to a strictly newer
version and publish a brand-new tag/Release. This script never creates, edits
or deletes a Release or tag; it only reads existing Releases/tags (via ``gh
api`` by default, or explicit ``--existing-releases``/``--existing-tags`` for
offline dry checks) and fails when the target tag/Release already exists or
when the manifest version is not newer than every existing release. The in-app
"check for updates" feature compares version numbers from ``/releases/latest``,
so a version bump is what makes update prompts appear.
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys

MANIFEST_VERSION_RE = re.compile(r'^version="([^"]+)"\s*$', re.M)
SEMVER_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
TAG_VERSION_RE = re.compile(r"^v?(\d+(?:\.\d+){0,3})$")
BUMP_HINT = "请先在 packaging/rust/manifest 递增版本号并发布新 tag"


def version_tuple(value: str):
    """Return a comparable numeric tuple for a manifest version like 1.3.0."""
    match = SEMVER_RE.match(value.strip())
    if not match:
        return None
    return tuple(int(part) for part in match.groups())


def tag_version_tuple(tag: str):
    """Best-effort numeric tuple for a release/tag name; None for non-semver."""
    match = TAG_VERSION_RE.match(tag.strip())
    if not match:
        return None
    parts = [int(part) for part in match.group(1).split(".")]
    while len(parts) < 3:
        parts.append(0)
    return tuple(parts)


def format_version(parts) -> str:
    return ".".join(str(part) for part in parts)


def normalize_tag(tag: str) -> str:
    tag = tag.strip()
    if tag.startswith(("v", "V")):
        tag = tag[1:]
    return tag


def split_tags(value: str):
    return [item.strip() for item in value.split(",") if item.strip()]


def read_manifest_version(path: str) -> str:
    try:
        with open(path, encoding="utf-8") as handle:
            text = handle.read()
    except OSError as exc:
        raise RuntimeError(f"无法读取 manifest {path}: {exc}") from exc
    match = MANIFEST_VERSION_RE.search(text)
    if not match:
        raise RuntimeError(f'未能从 {path} 解析 version="x.y.z"')
    version = match.group(1).strip()
    if version_tuple(version) is None:
        raise RuntimeError(f"{path} 中的版本号不是 x.y.z 形式: {version!r}")
    return version


def gh_api_lines(endpoint: str, jq: str):
    command = ["gh", "api", "--paginate", endpoint, "--jq", jq]
    try:
        result = subprocess.run(
            command,
            check=False,
            capture_output=True,
            text=True,
            encoding="utf-8",
            errors="replace",
        )
    except FileNotFoundError as exc:
        raise RuntimeError("未找到 gh CLI，无法查询现有 Releases/tags") from exc
    if result.returncode != 0:
        raise RuntimeError(
            f"gh api {endpoint} 失败（exit {result.returncode}）: "
            f"{result.stderr.strip() or result.stdout.strip()}"
        )
    return [line.strip() for line in result.stdout.splitlines() if line.strip()]


def fetch_existing(args):
    repo = (args.repo or os.environ.get("GITHUB_REPOSITORY", "")).strip()
    if args.existing_releases is not None:
        releases = split_tags(args.existing_releases)
    else:
        if not repo:
            raise RuntimeError(
                "需要 --repo 或 GITHUB_REPOSITORY 环境变量以查询现有 Releases"
            )
        releases = gh_api_lines(
            f"repos/{repo}/releases?per_page=100", ".[].tag_name"
        )
    if args.existing_tags is not None:
        tags = split_tags(args.existing_tags)
    else:
        if not repo:
            raise RuntimeError(
                "需要 --repo 或 GITHUB_REPOSITORY 环境变量以查询现有 tags"
            )
        tags = gh_api_lines(
            f"repos/{repo}/tags?per_page=100", ".[].name"
        )
    return releases, tags


def check_release(args) -> int:
    version = read_manifest_version(args.manifest)
    expected_tag = f"v{version}"
    tag = (args.tag or "").strip() or expected_tag

    if tag != expected_tag:
        print(
            f"ERROR: 指定的 tag {tag} 与 {args.manifest} 版本 {expected_tag} 不一致；"
            f"禁止复用旧 tag 或覆盖已有 Release，{BUMP_HINT}。",
            file=sys.stderr,
        )
        return 1

    release_tags, existing_tags = fetch_existing(args)

    normalized_releases = {normalize_tag(item) for item in release_tags}
    normalized_tags = {normalize_tag(item) for item in existing_tags}
    target_name = normalize_tag(tag)

    if target_name in normalized_releases:
        print(
            f"ERROR: Release {tag} 已存在，禁止覆盖/刷新已有版本 Release 资产或正文；"
            f"{BUMP_HINT}。",
            file=sys.stderr,
        )
        return 1

    if target_name in normalized_tags:
        print(
            f"ERROR: Tag {tag} 已存在，禁止复用或移动已发布 tag；{BUMP_HINT}。",
            file=sys.stderr,
        )
        return 1

    version_parts = version_tuple(version)
    candidates = []
    for item in list(release_tags) + list(existing_tags):
        parts = tag_version_tuple(item)
        if parts is not None:
            candidates.append(parts)

    if candidates:
        latest_parts = max(candidates)
        if version_parts <= latest_parts:
            latest = format_version(latest_parts)
            print(
                f"ERROR: 新版本 v{version} 必须高于现有最新发布版本 v{latest}；"
                "应用内「检查更新」基于版本号比较，只有递增版本号才能触发更新提示；"
                f"{BUMP_HINT}。",
                file=sys.stderr,
            )
            return 1
        latest_display = f"v{format_version(latest_parts)}"
    else:
        latest_display = "无"

    print(
        f"OK: {tag} 是高于现有最新版本（{latest_display}）的新版本，"
        "目标 tag 与 Release 均不存在，可以创建新版本发布（不会覆盖任何已有 Release）。"
    )
    return 0


def parse_args(argv=None):
    parser = argparse.ArgumentParser(
        description="校验发布版本号已递增且目标 tag/Release 尚不存在"
    )
    parser.add_argument(
        "--manifest",
        default="packaging/rust/manifest",
        help="包含 version=\"x.y.z\" 的套装 manifest 路径",
    )
    parser.add_argument(
        "--tag",
        default="",
        help="目标发布 tag；留空则使用 v<manifest version>",
    )
    parser.add_argument(
        "--repo",
        default=os.environ.get("GITHUB_REPOSITORY", ""),
        help="owner/repo；默认读取 GITHUB_REPOSITORY",
    )
    parser.add_argument(
        "--existing-releases",
        default=None,
        help="离线 dry-check：逗号分隔的现有 Release tag；提供后不调用 gh",
    )
    parser.add_argument(
        "--existing-tags",
        default=None,
        help="离线 dry-check：逗号分隔的现有 git tag；提供后不调用 gh",
    )
    return parser.parse_args(argv)


def configure_utf8_streams() -> None:
    for stream in (sys.stdout, sys.stderr):
        reconfigure = getattr(stream, "reconfigure", None)
        if reconfigure is not None:
            reconfigure(encoding="utf-8", errors="replace")


def main(argv=None) -> int:
    configure_utf8_streams()
    args = parse_args(argv)
    try:
        return check_release(args)
    except RuntimeError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
