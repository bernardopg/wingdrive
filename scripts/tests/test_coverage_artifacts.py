import runpy
import subprocess
import tempfile
import unittest
from pathlib import Path

scripts = Path(__file__).resolve().parents[1]
artifacts = runpy.run_path(str(scripts / "coverage-artifacts.py"))
validate = artifacts["validate"]
report = runpy.run_path(str(scripts / "coverage-report.py"))
lcov = "SF:core/src/lib.rs\nDA:1,2\nend_of_record\n"


class ArtifactTests(unittest.TestCase):
	def setUp(self):
		temp = tempfile.TemporaryDirectory()
		self.addCleanup(temp.cleanup)
		self.root = Path(temp.name)
		self.rust = self.root / "rust.lcov"
		self.rust.write_text(lcov)

	def test_rejects_different_commit_and_modified_lcov(self):
		validate(self.root, "rust", "abc", [], write=True)
		validate(self.root, "rust", "abc", [])
		with self.assertRaisesRegex(ValueError, "stale report"):
			validate(self.root, "rust", "def", [])
		self.rust.write_text(lcov.replace("1,2", "1,0"))
		with self.assertRaisesRegex(ValueError, "changed"):
			validate(self.root, "rust", "abc", [])

	def test_empty_and_missing_reports_fail(self):
		self.rust.write_text("SF:core/src/lib.rs\n")
		with self.assertRaisesRegex(ValueError, "empty coverage"):
			validate(self.root, "rust", "abc", [], write=True)
		self.rust.write_text(lcov + "SF:partial.rs\nDA:1,0\n")
		with self.assertRaisesRegex(ValueError, "truncated"):
			validate(self.root, "rust", "abc", [], write=True)
		self.rust.unlink()
		with self.assertRaisesRegex(ValueError, "missing rust.lcov"):
			validate(self.root, "rust", "abc", [], write=True)

	def test_missing_suite_reports_its_name_and_mobile_is_required(self):
		self.rust.unlink()
		tests = ["example.test.ts", *sorted(artifacts["NO_LCOV"])]
		with self.assertRaisesRegex(ValueError, "example.test.ts"):
			validate(self.root, "frontend", "abc", tests, write=True)
		(self.root / "1").mkdir()
		(self.root / "1/lcov.info").write_text(lcov)
		validate(self.root, "shared", "abc", tests, write=True)
		validate(self.root, "shared", "abc", tests)
		with self.assertRaisesRegex(ValueError, "another.test.ts"):
			validate(self.root, "shared", "abc", tests + ["another.test.ts"], write=True)
		with self.assertRaisesRegex(ValueError, "mobile"):
			validate(self.root, "frontend", "abc", tests, write=True)
		(self.root / "mobile").mkdir()
		(self.root / "mobile/lcov.info").write_text(lcov)
		validate(self.root, "frontend", "abc", tests, write=True)
		validate(self.root, "frontend", "abc", tests)
		self.rust.write_text(lcov)
		with self.assertRaisesRegex(ValueError, "unexpected"):
			validate(self.root, "frontend", "abc", tests)

	def test_small_denominator_blocks_publication_but_low_percentage_does_not(self):
		floors = {"core": {"min_lines": 10, "min_percent": 85}}
		validate_components = report["validate_components"]
		with self.assertRaisesRegex(ValueError, "Missing component core"):
			validate_components([], floors)
		with self.assertRaisesRegex(ValueError, "core: 8/9"):
			validate_components([dict(id="core", lines=9, covered=8)], floors)
		validate_components([dict(id="core", lines=10, covered=0)], floors)

	def test_interface_tests_and_core_integration_suites_are_registered(self):
		root = scripts.parent
		registered = set(artifacts["suites"]())
		integration = report["integration_targets"]((scripts / "ci-rust.sh").read_text())
		tracked = subprocess.check_output(
			["git", "ls-files", "-z", "--", "packages/interface/src", "core/tests", "apps/cli/tests"],
			cwd=root).decode().split("\0")
		tests = [p for p in tracked if ".test." in p or "/tests/" in p]
		rows = report["source_inventory"]({}, set(), tests, registered, integration)
		self.assertEqual([r["path"] for r in rows if r["status"] == "test outside collector"], [])

	def test_inventory_checks_linux_arrays_and_explicit_cargo_targets(self):
		script = "core_contract_tests=(one)\ncore_filesystem_tests=(# fixtures (Alice, Bob)\ntwo\n)\ncargo test --test three"
		targets = report["integration_targets"](script)
		self.assertEqual(targets, {"one", "two", "three"})
		paths = ["core/tests/one.rs", "apps/cli/tests/four.rs"]
		rows = report["source_inventory"]({}, set(), paths, set(), targets)
		self.assertEqual([r["status"] for r in rows], ["test outside collector", "excluded"])

	def test_inventory_distinguishes_unreported_estimated_excluded_and_zero(self):
		paths = ["core/src/unbuilt.rs", "packages/interface/missing.ts",
			"core/tests/ignored.rs", "apps/cli/src/unhit.rs", "packages/interface/foo.test.ts"]
		lines = {paths[1]: {2: 0}, paths[3]: {1: 0}}
		rows = report["source_inventory"](lines, {paths[1]}, paths, set())
		self.assertEqual({r["path"]: r["status"] for r in rows}, dict(zip(paths, [
			"absent from LLVM", "missing from Bun, estimated", "excluded", "zero hits", "test outside collector"
		])))
