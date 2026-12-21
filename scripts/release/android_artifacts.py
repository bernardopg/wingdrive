"""Check release permissions after Gradle merging and APK packaging."""

import argparse
import os
import re
import subprocess
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

ANDROID = "{http://schemas.android.com/apk/res/android}"
SIGNER = "f2044d7e7376d0facd6f24700cbe931e5d6cada6294baae963ab6358ed12a855"


def check_manifest(root, package, version=None, code=None):
    if root.get("package") != package:
        raise ValueError("unexpected Android package")
    for name, value in [("versionName", version), ("versionCode", code)]:
        if value is not None and root.get(ANDROID + name) != value:
            raise ValueError(f"unexpected {name}")
    app = root.find("application")
    if app is None or app.get(ANDROID + "allowBackup") != "false":
        raise ValueError("allowBackup must be explicitly false")
    if app.get(ANDROID + "debuggable", "false") != "false":
        raise ValueError("release must not be debuggable")
    camera = False
    for item in root:
        if not item.tag.startswith("uses-permission"):
            continue
        name = item.get(ANDROID + "name")
        if name in {
            "android.permission.RECORD_AUDIO",
            "android.permission.SYSTEM_ALERT_WINDOW",
        }:
            raise ValueError(f"unexpected permission {name}")
        if (
            name == "android.permission.CAMERA"
            and item.get(ANDROID + "maxSdkVersion") is None
        ):
            camera = True
    if not camera:
        raise ValueError("missing unrestricted CAMERA permission")


def check_signer(output):
    digests = re.findall(r"certificate SHA-256 digest: ([0-9a-fA-F]+)", output)
    if [value.lower() for value in digests] != [SIGNER]:
        raise ValueError("APK signing identity changed or is ambiguous")


def check_pairing_camera(path):
    # Metro can resolve the iOS fallback even if Android autolinking excluded Expo Camera.
    with zipfile.ZipFile(path) as apk:
        bundle = apk.read("assets/index.android.bundle")
    if b"ExpoCamera" in bundle or b"PairingCamera" not in bundle:
        raise ValueError("Android bundle must load PairingCamera instead of ExpoCamera")


def apk_sizes(path):
    """Count stored APK bytes separately from the size of unpacked native libraries."""
    sizes = {}
    with zipfile.ZipFile(path) as apk:
        for entry in apk.infolist():
            name = entry.filename
            if name.startswith("lib/") and name.endswith(".so"):
                abi = name.split("/")[1]
                group = (
                    "Rust core"
                    if name.endswith("/libwing_mobile_core.so")
                    else "Other native"
                )
                group += f" ({abi})"
            elif name == "assets/index.android.bundle":
                group = "Hermes"
            elif name.endswith(".dex"):
                group = "DEX"
            elif name.startswith("res/") or name == "resources.arsc":
                group = "Resources"
            else:
                group = "Other"
            packed, raw = sizes.get(group, (0, 0))
            sizes[group] = (packed + entry.compress_size, raw + entry.file_size)
    overhead = path.stat().st_size - sum(packed for packed, _ in sizes.values())
    sizes["ZIP headers, alignment and signing"] = (overhead, overhead)
    return sizes


def size_report(path):
    rows = ["| APK component | APK bytes | Unpacked bytes |", "|---|---:|---:|"]
    for group, (packed, raw) in sorted(apk_sizes(path).items()):
        rows.append(f"| {group} | {packed:,} | {raw:,} |")
    rows.append(f"| Total APK | {path.stat().st_size:,} | |")
    return "\n".join(rows)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("--merged", type=Path)
    parser.add_argument("--version")
    parser.add_argument("--code")
    parser.add_argument(
        "--bundle", type=Path, help="require the stable signer on both artifacts"
    )
    parser.add_argument("--check-camera", action="store_true")
    args = parser.parse_args()
    if args.check_camera:
        check_pairing_camera(args.apk)
    sdk = Path(os.environ["ANDROID_HOME"])
    analyzer = sdk / "cmdline-tools/latest/bin/apkanalyzer"
    if args.merged:
        check_manifest(ET.parse(args.merged).getroot(), "com.wingdrive.app")
    xml = subprocess.check_output([analyzer, "manifest", "print", args.apk])
    check_manifest(ET.fromstring(xml), "com.wingdrive.app", args.version, args.code)
    report = size_report(args.apk)
    print(report)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with open(summary, "a", encoding="utf-8") as output:
            print(report, file=output)
    if args.bundle:
        signer = max(
            (sdk / "build-tools").glob("*/apksigner"),
            key=lambda path: tuple(map(int, re.findall(r"\d+", path.parent.name))),
        )
        check_signer(
            subprocess.check_output(
                [signer, "verify", "--print-certs", args.apk], text=True
            )
        )
        subprocess.run(
            [
                "java",
                Path(__file__).with_name("VerifyBundle.java"),
                args.bundle,
                SIGNER,
            ],
            check=True,
        )


if __name__ == "__main__":
    main()
