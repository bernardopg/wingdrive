#!/usr/bin/env python3
"""Checks the Android store listing in fastlane/metadata/android against the store limits.

Usage: check_store_metadata.py [metadata-dir]

Google Play, F-Droid and IzzyOnDroid read these files. Every locale needs a title (30
characters), a short description (80), a full description (4000), and from 2 to 8 phone
screenshots whose long side is at most twice the short side. Changelogs take 500
characters. The icon is 512x512 and the feature graphic 1024x500. Exits 1 on any problem.
"""

from __future__ import annotations

import pathlib
import struct
import sys

LIMITS = {"title.txt": 30, "short_description.txt": 80, "full_description.txt": 4000}
CHANGELOG_LIMIT = 500
REQUIRED_LOCALES = ("en-US", "pt-BR")


def png_size(path: pathlib.Path) -> tuple[int, int]:
    data = path.read_bytes()[:24]
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError("not a PNG")
    return struct.unpack(">II", data[16:24])


def check_locale(locale: pathlib.Path) -> list[str]:
    problems: list[str] = []
    for name, limit in LIMITS.items():
        path = locale / name
        if not path.is_file():
            problems.append(f"{path}: missing")
            continue
        length = len(path.read_text(encoding="utf-8").strip())
        if not 0 < length <= limit:
            problems.append(f"{path}: {length} characters, the limit is {limit}")
    for path in sorted((locale / "changelogs").glob("*.txt")):
        length = len(path.read_text(encoding="utf-8").strip())
        if length > CHANGELOG_LIMIT:
            problems.append(f"{path}: {length} characters, the limit is {CHANGELOG_LIMIT}")
    images = locale / "images"
    for name, size in (("icon.png", (512, 512)), ("featureGraphic.png", (1024, 500))):
        path = images / name
        if not path.is_file():
            problems.append(f"{path}: missing")
        elif png_size(path) != size:
            problems.append(f"{path}: {png_size(path)}, expected {size}")
    shots = sorted((images / "phoneScreenshots").glob("*.png"))
    if not 2 <= len(shots) <= 8:
        problems.append(f"{images / 'phoneScreenshots'}: {len(shots)} screenshots, Play takes 2 to 8")
    for path in shots:
        width, height = png_size(path)
        short, long = sorted((width, height))
        if short < 320 or long > 3840 or long > 2 * short:
            problems.append(f"{path}: {width}x{height}; sides must be 320 to 3840 px and at most 2:1")
    return problems


def main(argv: list[str]) -> int:
    root = pathlib.Path(argv[0] if argv else pathlib.Path(__file__).resolve().parents[2] / "fastlane/metadata/android")
    problems: list[str] = []
    for name in REQUIRED_LOCALES:
        if not (root / name).is_dir():
            problems.append(f"{root / name}: missing locale")
    for locale in sorted(path for path in root.iterdir() if path.is_dir()):
        problems.extend(check_locale(locale))
    for problem in problems:
        print(problem)
    if not problems:
        print(f"{root}: store listing within limits")
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
