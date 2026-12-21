import importlib.util
import sys
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPT = ROOT / "scripts" / "coverage-report.py"


def load_module():
	spec = importlib.util.spec_from_file_location("coverage_report", SCRIPT)
	module = importlib.util.module_from_spec(spec)
	assert spec.loader is not None
	sys.modules[spec.name] = module
	spec.loader.exec_module(module)
	return module


report = load_module()


RUST = """\
pub fn add(a: u32, b: u32) -> u32 {
	a + b
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn braces_in_literals_do_not_end_the_module() {
		let s = "}}}";
		let c = '}';
		let r = r#"{"key": "}"}"#;
		// } a closing brace in a comment
		/* } and in a block comment */
		assert_eq!(add(1, 2), 3);
		let _ = (s, c, r);
	}
}

pub fn after() -> &'static str {
	"still production"
}

#[cfg(all(test, unix))]
fn helper<'a>(x: &'a str) -> &'a str {
	x
}

#[cfg(test)]
mod more;

#[cfg(test)]
#[path = "args/matrix.rs"]
mod matrix;

#[cfg(any(test, feature = "x"))]
pub fn not_test_only() {}
"""


class RustTestLinesTest(unittest.TestCase):
	def setUp(self):
		self.lines, self.modules = report.rust_test_lines(RUST)
		self.source = RUST.splitlines()

	def line_of(self, needle):
		return next(i for i, line in enumerate(self.source, 1) if needle in line)

	def test_inline_test_module_is_excluded_to_its_closing_brace(self):
		start = self.line_of("#[cfg(test)]")
		end = self.line_of("let _ = (s, c, r);") + 2
		self.assertTrue(set(range(start, end + 1)) <= self.lines)

	def test_production_code_around_the_module_is_kept(self):
		for needle in ("pub fn add", "a + b", "pub fn after", '"still production"', "pub fn not_test_only"):
			self.assertNotIn(self.line_of(needle), self.lines, needle)

	def test_cfg_all_test_items_are_excluded(self):
		self.assertIn(self.line_of("fn helper"), self.lines)
		self.assertIn(self.line_of("fn helper") + 1, self.lines)

	def test_out_of_line_test_module_is_reported(self):
		self.assertEqual(self.modules, ["more", "args/matrix.rs"])
		self.assertIn(self.line_of("mod more;"), self.lines)

	def test_mask_keeps_line_numbers(self):
		masked = report._rust_code_mask(RUST)
		self.assertEqual(masked.count("\n"), RUST.count("\n"))
		self.assertNotIn("}}}", masked)


class RustTestScopeTest(unittest.TestCase):
	def test_out_of_line_modules_become_whole_test_files(self):
		scope = report.rust_test_scope(["apps/cli/src/domains/redundancy/args.rs", "apps/cli/src/main.rs"])
		self.assertIsNone(scope["apps/cli/src/domains/redundancy/args/matrix.rs"])
		self.assertTrue(scope["apps/cli/src/domains/redundancy/args.rs"])

	def test_drop_rust_test_code_keeps_production_lines(self):
		rel = "apps/cli/src/domains/redundancy/args.rs"
		text = (report.ROOT / rel).read_text().splitlines()
		test_start = next(i for i, line in enumerate(text, 1) if line.startswith("#[cfg(test)]"))
		lines = {rel: {1: 1, test_start: 1}, "apps/cli/src/domains/redundancy/args/matrix.rs": {1: 1}}
		report.drop_rust_test_code(lines)
		self.assertEqual(lines, {rel: {1: 1}})


class TypeScriptEstimateTest(unittest.TestCase):
	SOURCE = """\
import { a } from "./a";
import type { B } from "./b";

// comment
/**
 * Doc comment
 */
export interface Props {
	value: number;
	nested: { inner: string };
}

export type Kind =
	| "one"
	| "two";

export function run(props: Props) {
	if (!props.value) {
		throw new Error("no value");
	}
	return a(props.value);
}
"""

	def test_counts_executable_lines_only(self):
		lines = report.estimate_ts_lines(self.SOURCE)
		source = self.SOURCE.splitlines()
		counted = [source[n - 1].strip() for n in lines]
		self.assertEqual(
			counted,
			[
				'import { a } from "./a";',
				"export function run(props: Props) {",
				"if (!props.value) {",
				'throw new Error("no value");',
				"return a(props.value);",
			],
		)


class ExclusionTest(unittest.TestCase):
	def test_test_support_and_build_output_are_excluded(self):
		for rel in (
			"packages/ts-client/src/__tests__/client.test.ts",
			"packages/ts-client/src/__fixtures__/data.ts",
			"packages/ui/src/Button.stories.tsx",
			"packages/ui/src/Button.spec.ts",
			"packages/wingdrive-ai/dist/index.js",
			"core/examples/demo.rs",
			"core/src/ops/search/tests/mod.rs",
		):
			self.assertTrue(report.is_excluded(rel), rel)

	def test_sources_are_kept(self):
		for rel in ("packages/ts-client/src/client.ts", "core/src/lib.rs", "apps/mobile/src/App.tsx"):
			self.assertFalse(report.is_excluded(rel), rel)


class UntestedFrontendTest(unittest.TestCase):
	def test_shared_scope_estimates_unimported_packages_but_not_mobile(self):
		lines = {}
		added = report.add_untested_frontend(lines, has_frontend=True, shared_only=True)
		self.assertTrue(any(path.startswith("packages/interface/") for path in added))
		self.assertTrue(all(path.startswith("packages/") for path in added))

	def test_untested_files_are_added_only_with_frontend_reports(self):
		lines = {}
		self.assertEqual(report.add_untested_frontend(lines, has_frontend=False), [])
		self.assertEqual(lines, {})

	def test_untested_files_are_added_as_uncovered(self):
		lines = {}
		added = report.add_untested_frontend(lines, has_frontend=True)
		self.assertTrue(added)
		for rel in added:
			self.assertTrue(rel.endswith((".ts", ".tsx")))
			self.assertFalse(rel.endswith(".d.ts"))
			self.assertTrue(all(hits == 0 for hits in lines[rel].values()))

	def test_files_with_reports_are_left_alone(self):
		rel = "packages/ts-client/src/client.ts"
		lines = {rel: {1: 3}}
		report.add_untested_frontend(lines, has_frontend=True)
		self.assertEqual(lines[rel], {1: 3})


class RatchetScopeTest(unittest.TestCase):
	def test_ratchet_uses_the_same_exclusions(self):
		spec = importlib.util.spec_from_file_location("coverage_ratchet_scope", ROOT / "scripts" / "coverage-ratchet.py")
		ratchet = importlib.util.module_from_spec(spec)
		spec.loader.exec_module(ratchet)
		self.assertEqual(ratchet.SKIP_PARTS, report.SKIP)
		self.assertEqual(ratchet.TEST_MARKERS, report.TEST_MARKERS)


class StatsTest(unittest.TestCase):
	def test_untested_files_are_counted(self):
		s = report.stats({"a.ts": {1: 0, 2: 0}, "b.ts": {1: 1, 2: 0}})
		self.assertEqual((s["files"], s["untested_files"], s["lines"], s["covered"], s["percent"]), (2, 1, 4, 1, 25.0))


if __name__ == "__main__":
	unittest.main()
