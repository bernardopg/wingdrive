#!/usr/bin/env python3
"""Writes the Google Play "What's new" text of a version from CHANGELOG.md.

Usage:
  play_notes.py <version> <output.txt>
  play_notes.py --self-test

Play takes 500 characters per language. The text lists the first sentence of each
CHANGELOG bullet that mentions Android, then of the other bullets, while they fit, and
ends with a link to the full changelog. The same file goes to
fastlane/metadata/android/en-US/changelogs/<versionCode>.txt, which F-Droid reads.
"""

from __future__ import annotations

import pathlib
import re
import sys

sys.path.insert(0, str(pathlib.Path(__file__).resolve().parent))

import changelog  # noqa: E402

LIMIT = 500
FOOTER = "Full changelog: https://wingdrive.org/changelog"
# Bullets about the desktop, the server or the command line say nothing to a phone user.
OTHER_PLATFORMS = re.compile(
    r"\b(Windows|macOS|Linux|Flatpak|AUR|desktop|server|Docker|compose|container|CLI|"
    r"wing [a-z]+|Explorer|tray|AppImage|repository|README|adapters?|daemon)\b",
    re.IGNORECASE,
)


def bullets(body: str) -> list[str]:
    """Joins each top-level bullet with its wrapped lines."""
    items: list[str] = []
    for line in body.splitlines():
        if line.startswith("- "):
            items.append(line[2:].strip())
        elif line.startswith("  ") and items:
            items[-1] += " " + line.strip()
    return items


def first_sentence(text: str) -> str:
    text = re.sub(r"`([^`]*)`", r"\1", text)
    text = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", text)
    match = re.match(r"(.+?[.!?])(\s|$)", text)
    return (match.group(1) if match else text).strip()


def notes(body: str) -> str:
    items = bullets(body)
    android = [item for item in items if item.lower().startswith("android")]
    general = [item for item in items if item not in android and not OTHER_PLATFORMS.search(item)]
    lines: list[str] = []
    budget = LIMIT - len(FOOTER) - 1
    for item in android + general:
        sentence = first_sentence(re.sub(r"^Android:\s*", "", item))
        line = f"• {sentence}"
        if sum(len(existing) + 1 for existing in lines) + len(line) + 1 > budget:
            continue
        lines.append(line)
    if not lines:
        lines.append("• Fixes and improvements.")
    return "\n".join(lines + [FOOTER])


def self_test() -> None:
    body = (
        "### Added\n\n- Android: Settings > Background keeps syncing. More detail here.\n"
        "- Windows: a tray icon.\n- The search finds `notes` and\n  issues. Second sentence.\n"
    )
    text = notes(body)
    assert text.startswith("• Settings > Background keeps syncing.\n"), text
    assert "Windows" not in text, text
    assert "• The search finds notes and issues.\n" in text, text
    long_body = "".join(f"- Android: item {n} " + "x" * 80 + ".\n" for n in range(20))
    assert len(notes(long_body)) <= LIMIT
    print("ok")


def main(argv: list[str]) -> int:
    if argv == ["--self-test"]:
        self_test()
        return 0
    if len(argv) != 2:
        print(__doc__, file=sys.stderr)
        return 2
    version, output = argv
    root = pathlib.Path(__file__).resolve().parents[2]
    _, sections = changelog.parse((root / "CHANGELOG.md").read_text())
    text = notes(changelog.section_body(sections, version))
    pathlib.Path(output).parent.mkdir(parents=True, exist_ok=True)
    pathlib.Path(output).write_text(text + "\n")
    print(f"{output}: {len(text)} characters")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
