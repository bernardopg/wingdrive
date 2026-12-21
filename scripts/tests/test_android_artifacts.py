"""Regression checks for the manifests and release signing policy."""

import subprocess
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zipfile
from pathlib import Path

from scripts.release.android_artifacts import (
    ANDROID,
    SIGNER,
    apk_sizes,
    check_manifest,
    check_pairing_camera,
    check_signer,
)


class AndroidArtifacts(unittest.TestCase):
    def setUp(self):
        self.package = "com.wingdrive.app"
        self.root = ET.fromstring(
            f'<manifest xmlns:android="{ANDROID[1:-1]}" package="{self.package}" '
            'android:versionName="3.16.1" android:versionCode="3160199">'
            '<uses-permission android:name="android.permission.CAMERA"/>'
            '<application android:allowBackup="false"/></manifest>'
        )

    def test_android_camera_bundle(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "test.apk"
            for bundle in [
                b"ExpoCamera",
                b"PairingCamera ExpoCamera",
                b"",
                b"PairingCamera",
            ]:
                with zipfile.ZipFile(path, "w") as apk:
                    apk.writestr("assets/index.android.bundle", bundle)
                if bundle == b"PairingCamera":
                    check_pairing_camera(path)
                else:
                    with self.assertRaisesRegex(ValueError, "PairingCamera"):
                        check_pairing_camera(path)

    def test_apk_size_preserves_abis_and_compression(self):
        with tempfile.TemporaryDirectory() as root:
            path = Path(root) / "test.apk"
            with zipfile.ZipFile(path, "w") as apk:
                apk.writestr(
                    "lib/arm64-v8a/libwing_mobile_core.so",
                    b"a" * 4096,
                    zipfile.ZIP_DEFLATED,
                )
                apk.writestr("lib/x86_64/libother.so", b"abcd")
                apk.writestr("assets/index.android.bundle", b"js")
                apk.writestr("classes2.dex", b"dex")
                apk.writestr("res/test", b"r")
            sizes = apk_sizes(path)
            packed, raw = sizes["Rust core (arm64-v8a)"]
            self.assertLess(packed, raw)
            self.assertEqual(raw, 4096)
            self.assertEqual(sizes["Other native (x86_64)"], (4, 4))
            self.assertEqual(sizes["Hermes"], (2, 2))
            self.assertEqual(sizes["DEX"], (3, 3))
            self.assertEqual(sizes["Resources"], (1, 1))
            self.assertEqual(sum(row[0] for row in sizes.values()), path.stat().st_size)

    def test_release(self):
        check_manifest(self.root, self.package, "3.16.1", "3160199")

    def test_wrong_identity_or_version(self):
        for args in [
            ("other",),
            (self.package, "3.16.0"),
            (self.package, None, "3160099"),
        ]:
            with self.subTest(args=args), self.assertRaises(ValueError):
                check_manifest(self.root, *args)

    def test_backup_or_debuggable(self):
        app = self.root.find("application")
        for attrs in [
            {},
            {"allowBackup": "true"},
            {"allowBackup": "false", "debuggable": "true"},
        ]:
            app.attrib = {ANDROID + key: value for key, value in attrs.items()}
            with self.subTest(attrs=attrs), self.assertRaises(ValueError):
                check_manifest(self.root, self.package)

    def test_unexpected_permissions(self):
        for tag in ["uses-permission", "uses-permission-sdk-23"]:
            for name in ["SYSTEM_ALERT_WINDOW", "RECORD_AUDIO"]:
                item = ET.SubElement(
                    self.root, tag, {ANDROID + "name": "android.permission." + name}
                )
                with (
                    self.subTest(tag=tag, name=name),
                    self.assertRaisesRegex(ValueError, name),
                ):
                    check_manifest(self.root, self.package)
                self.root.remove(item)

    def test_camera_missing_or_limited(self):
        camera = self.root.find("uses-permission")
        camera.set(ANDROID + "maxSdkVersion", "30")
        with self.assertRaisesRegex(ValueError, "CAMERA"):
            check_manifest(self.root, self.package)
        self.root.remove(camera)
        with self.assertRaisesRegex(ValueError, "CAMERA"):
            check_manifest(self.root, self.package)

    def test_only_the_published_certificate(self):
        line = f"Signer #1 certificate SHA-256 digest: {SIGNER}\n"
        check_signer(line)
        for output in ["", line.replace(SIGNER, "0" * 64), line * 2]:
            with self.assertRaises(ValueError):
                check_signer(output)

    def test_unsigned_bundle(self):
        with tempfile.TemporaryDirectory() as directory:
            bundle = Path(directory) / "unsigned.aab"
            with zipfile.ZipFile(bundle, "w") as archive:
                archive.writestr("base/manifest/AndroidManifest.xml", b"fixture")
            verifier = Path(__file__).resolve().parents[1] / "release/VerifyBundle.java"
            result = subprocess.run(
                ["java", verifier, bundle, SIGNER],
                check=False,
                capture_output=True,
                text=True,
            )
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Unsigned or ambiguous entry", result.stderr)
