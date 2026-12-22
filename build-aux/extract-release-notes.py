#!/usr/bin/env python3
"""Extract AppStream release notes as Markdown for a given version."""

import re
import sys
import xml.etree.ElementTree as ET
from pathlib import Path


def render_inline(element: ET.Element) -> str:
    parts = [element.text or ""]
    for child in element:
        if child.tag == "em":
            parts.append(f"*{render_inline(child)}*")
        elif child.tag == "strong":
            parts.append(f"**{render_inline(child)}**")
        elif child.tag == "code":
            parts.append(f"`{render_inline(child)}`")
        else:
            parts.append(render_inline(child))
        parts.append(child.tail or "")
    return "".join(parts)


def normalize(text: str) -> str:
    return re.sub(r"\s+", " ", text).strip()


def render_release(release: ET.Element) -> str:
    description = release.find("description")
    if description is None:
        return ""

    blocks = []
    for child in description:
        if child.tag == "p":
            blocks.append(normalize(render_inline(child)))
        elif child.tag == "ul":
            items = [
                f"- {normalize(render_inline(item))}"
                for item in child
                if item.tag == "li"
            ]
            blocks.append("\n".join(items))
        elif child.tag == "ol":
            items = [
                f"1. {normalize(render_inline(item))}"
                for item in child
                if item.tag == "li"
            ]
            blocks.append("\n".join(items))

    return "\n\n".join(block for block in blocks if block)


def main() -> int:
    if len(sys.argv) != 2:
        print(f"Usage: {sys.argv[0]} VERSION", file=sys.stderr)
        return 2

    version = sys.argv[1]
    metainfo = Path(__file__).resolve().parent.parent / "data" / "io.github.bjesus.Practal.metainfo.xml.in.in"
    root = ET.parse(metainfo).getroot()
    releases = root.find("releases")
    if releases is None:
        print("No releases found in metainfo", file=sys.stderr)
        return 1

    for release in releases:
        if release.get("version") == version:
            notes = render_release(release)
            if not notes:
                print(f"No description for version {version}", file=sys.stderr)
                return 1
            print(notes)
            return 0

    print(f"Version {version} not found in metainfo", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
