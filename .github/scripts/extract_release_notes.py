#!/usr/bin/env python3
"""Print the RELEASE_NOTES.md section that belongs to the given version."""
import pathlib
import re
import sys

version = sys.argv[1] if len(sys.argv) > 1 else ""
text = pathlib.Path("RELEASE_NOTES.md").read_text(encoding="utf-8")
match = re.search(rf"^## .*?v{re.escape(version)}\b.*$", text, re.M)
if not match:
    print(f"光鸭网盘 fnOS v{version} 自动构建发布（x86_64 / arm）。")
    sys.exit(0)
rest = text[match.end():]
next_heading = re.search(r"^## ", rest, re.M)
section = text[match.start(): match.end() + (next_heading.start() if next_heading else len(rest))]
print(section.strip())
