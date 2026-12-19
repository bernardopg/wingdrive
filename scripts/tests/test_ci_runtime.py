"""Regression tests for change detection and prebuilt integration suites."""

import os
import sys
from pathlib import Path
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parents[1]


class RuntimeTests(unittest.TestCase):
	def setUp(self):
		tmp = tempfile.TemporaryDirectory()
		self.addCleanup(tmp.cleanup)
		self.root = Path(tmp.name)

	def command(self, *args, **kwargs):
		return subprocess.run(args, cwd=self.root, text=True, capture_output=True, **kwargs)

	def test_release_and_real_changes(self):
		self.command("git", "init", "-q", check=True)
		plist = self.root / "apps/mobile/ios/WingDrive/Info.plist"
		manifest = self.root / "apps/mobile/modules/wing-mobile-core/core/Cargo.toml"
		for path in (plist, manifest):
			path.parent.mkdir(parents=True)
		for version, field in (("1.0.0", "ShortVersionString"), ("1.0.1", "ShortVersionString"), ("1.0.2", "Version")):
			plist.write_text(f"  <key>CFBundle{field}</key>\n  <string>{version}</string>\n")
			manifest.write_text(f'[package]\nversion = "{version}"\n' + ('other = true\n' if field == "Version" else ""))
			self.command("git", "add", ".", check=True)
			self.command("git", "-c", "user.name=Test", "-c", "user.email=test@example.org",
				"commit", "-qm", version, check=True)
		diff = SCRIPTS / "ci-changed-files.sh"
		self.assertEqual(self.command(diff, "HEAD~2...HEAD~1", check=True).stdout, "")
		self.assertEqual(set(self.command(diff, "HEAD~1...HEAD", check=True).stdout.splitlines()),
			{str(path.relative_to(self.root)) for path in (manifest, plist)})

	def test_scopes(self):
		for files, expected in [
			("justfile\nscripts/mobile-ios-sim-core.sh\ndocs/mobile.mdx", "none"),
			("scripts/coverage-rust.sh\n.github/workflows/coverage.yml", "none"),
			("justfile\ncore/src/lib.rs", "full"),
			("scripts/ci-suites.py", "full"),
			("apps/mobile/modules/wing-mobile-core/core/Cargo.toml", "mobile"),
		]:
			self.assertEqual(self.command(SCRIPTS / "ci-scope.sh", input=files, check=True).stdout.strip(),
				"scope=" + expected)

	@unittest.skipUnless(sys.platform == "linux", "Linux CI runner")
	def test_prebuilt_suites(self):
		(self.root / "Cargo.toml").write_text('[package]\nname="fixture"\nversion="0.1.0"\nedition="2021"\n')
		(self.root / "tests").mkdir()
		for name, body in {
			"good": 'assert!(std::path::Path::new("Cargo.toml").exists())',
			"serial": 'assert!(std::env::args().any(|arg| arg == "--test-threads=1"))',
			"bad": 'panic!("expected failure")',
		}.items():
			(self.root / f"tests/{name}.rs").write_text(f"#[test] fn check() {{ {body}; }}")
		build = self.command("cargo", "test", "--offline", "--no-run", "--message-format=json-render-diagnostics",
			env={**os.environ, "CARGO_TARGET_DIR": str(self.root / "target")}, check=True)
		(self.root / "messages").write_text(build.stdout)
		cmd = ("python3", SCRIPTS / "ci-suites.py", "messages")
		self.command(*cmd, "good", "serial:serial", check=True)
		failed = self.command(*cmd, "good", "bad")
		self.assertEqual(failed.returncode, 1)
		self.assertIn("expected failure", failed.stdout)
		self.assertIn("Running good (exit 0)", failed.stdout)
		self.assertNotEqual(self.command(*cmd, "missing").returncode, 0)
