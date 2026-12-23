#!/usr/bin/env python3
"""Extract the CHANGELOG.md section for a release tag or version."""

import argparse
from pathlib import Path
import re
import sys

HEADING_END_RE = re.compile(r"^##\s+")
LINK_REF_RE = re.compile(r"^\[[^\]]+\]:\s+\S+")


def extract_section(changelog_text: str, version: str) -> str | None:
    heading_re = re.compile(
        rf"^##\s+(?:\[v?{re.escape(version)}\]|v?{re.escape(version)})(?:\s|$)"
    )

    lines = changelog_text.splitlines()
    collecting = False
    collected: list[str] = []

    for line in lines:
        if not collecting:
            if heading_re.match(line):
                collecting = True
            continue
        if HEADING_END_RE.match(line):
            break
        collected.append(line)

    if not collecting:
        return None

    # Drop trailing blank lines and Keep-a-Changelog link-reference definitions at EOF.
    while collected and (not collected[-1].strip() or LINK_REF_RE.match(collected[-1])):
        collected.pop()
    while collected and not collected[0].strip():
        collected.pop(0)

    return "\n".join(collected)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("tag", help="Release tag or version (e.g. v1.0.0 or 1.0.0)")
    parser.add_argument(
        "--changelog",
        type=Path,
        default=Path("CHANGELOG.md"),
        help="Path to CHANGELOG.md (default: CHANGELOG.md)",
    )
    args = parser.parse_args()

    version = args.tag.removeprefix("v")
    if not args.changelog.is_file():
        print(f"::error::Changelog file not found: {args.changelog}", file=sys.stderr)
        return 1

    body = extract_section(args.changelog.read_text(encoding="utf-8"), version)
    if body is None:
        print(
            f"::error::{args.changelog} has no section for version {version} (tag {args.tag}).",
            file=sys.stderr,
        )
        return 1
    if not body:
        print(
            f"::error::{args.changelog} section for version {version} is empty.",
            file=sys.stderr,
        )
        return 1

    print(body)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
