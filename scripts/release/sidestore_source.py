#!/usr/bin/env python3
"""Write the `sidestore-source.json` that SideStore and AltStore read to offer updates.

Usage: sidestore_source.py <tag> <dist-dir> [repository]

The iOS app is not signed (there is no Apple Developer Program membership), so it reaches
an iPhone through a sideloading store that signs it with a free Apple ID. Adding
`https://github.com/<repository>/releases/latest/download/sidestore-source.json` as a
source in that store makes each stable release show up as an update. The file lists the
unsigned `.ipa` found in <dist-dir>; without one nothing is written.
"""

import datetime
import json
import pathlib
import sys

BUNDLE_ID = "com.wingdrive.app"
MIN_OS = "18.0"
TINT = "7C5CFF"


def source(tag: str, dist: pathlib.Path, repository: str, date: str = "") -> dict | None:
    version = tag.removeprefix("v")
    ipa = dist / f"WingDrive-{version}-ios-unsigned.ipa"
    if not ipa.is_file():
        return None
    releases = f"https://github.com/{repository}/releases"
    icon = f"https://raw.githubusercontent.com/{repository}/{tag}/apps/mobile/icon.png"
    date = date or datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
    notes = f"Release notes: {releases}/tag/{tag}"
    return {
        "name": "WingDrive",
        "identifier": "org.wingdrive.source",
        "subtitle": "Your files across your devices",
        "description": "Official WingDrive builds for iPhone. Each stable release appears here as an update.",
        "website": "https://wingdrive.org",
        "iconURL": icon,
        "tintColor": TINT,
        "sourceURL": f"{releases}/latest/download/sidestore-source.json",
        "apps": [
            {
                "name": "WingDrive",
                "bundleIdentifier": BUNDLE_ID,
                "developerName": "WingDrive",
                "subtitle": "Your files across your devices",
                "localizedDescription": (
                    "WingDrive is a file manager that shows the files of all your devices in one place "
                    "and syncs them peer to peer, without a cloud account."
                ),
                "iconURL": icon,
                "tintColor": TINT,
                "category": "utilities",
                "screenshots": [],
                "versions": [
                    {
                        # Apple accepts three integers only, so the app drops the pre-release part.
                        "version": version.split("-")[0],
                        "date": date,
                        "localizedDescription": notes,
                        "downloadURL": f"{releases}/download/{tag}/{ipa.name}",
                        "size": ipa.stat().st_size,
                        "minOSVersion": MIN_OS,
                    }
                ],
                "appPermissions": {"entitlements": [], "privacy": {}},
            }
        ],
        "news": [],
    }


def main() -> int:
    if sys.argv[1:] == ["--self-test"]:
        import tempfile

        with tempfile.TemporaryDirectory() as tmp:
            dist = pathlib.Path(tmp)
            assert source("v3.10.0", dist, "owner/repo") is None
            (dist / "WingDrive-3.10.0-rc.1-ios-unsigned.ipa").write_bytes(b"x" * 7)
            data = source("v3.10.0-rc.1", dist, "owner/repo", "2026-12-01T00:00:00Z")
            entry = data["apps"][0]["versions"][0]
            assert entry["version"] == "3.10.0" and entry["size"] == 7, entry
            assert entry["downloadURL"] == (
                "https://github.com/owner/repo/releases/download/v3.10.0-rc.1/WingDrive-3.10.0-rc.1-ios-unsigned.ipa"
            ), entry
            assert data["sourceURL"].endswith("/releases/latest/download/sidestore-source.json")
        print("ok")
        return 0
    if len(sys.argv) not in (3, 4):
        print(__doc__, file=sys.stderr)
        return 2
    tag, dist = sys.argv[1], pathlib.Path(sys.argv[2])
    repository = sys.argv[3] if len(sys.argv) == 4 else "bernardopg/wingdrive"
    data = source(tag, dist, repository)
    if data is None:
        print("No unsigned .ipa found; sidestore-source.json not written", file=sys.stderr)
        return 0
    (dist / "sidestore-source.json").write_text(json.dumps(data, indent=2) + "\n")
    print(f"sidestore-source.json lists {data['apps'][0]['versions'][0]['downloadURL']}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
