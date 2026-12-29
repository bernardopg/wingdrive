"""Bind each collector's LCOV files to the checkout and verify them before publishing."""
import argparse
import hashlib
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
# These read source text, generated text, JSON or built bundles, or skip when the private runtime is absent.
NO_LCOV = {
	"apps/tauri/src/styles.test.js",
	"packages/ts-client/src/__tests__/generated-collections.test.ts",
	"packages/interface/src/i18n/catalogParity.test.ts",
	"packages/interface/src/theme/fixedColors.test.ts",
	"apps/tauri/src/stubs/wingbot-live.test.js",
}


def suites():
	return (ROOT / "scripts/ci-frontend-tests.txt").read_text().splitlines()


def manifest(folder, collector, commit, tests):
	paths = {p.relative_to(folder).as_posix(): p for p in folder.rglob("*")
		if p.name == "lcov.info" or p.suffix == ".lcov"}
	if collector == "rust":
		expected = {"rust.lcov": "Rust workspace"}
	else:
		if not tests:
			raise ValueError("frontend has no scheduled test files")
		expected = {f"{i}/lcov.info": test for i, test in enumerate(tests, 1)}
		if collector == "frontend":
			expected["mobile/lcov.info"] = "mobile"
	if paths.keys() - expected.keys():
		raise ValueError(f"{collector} has unexpected reports: {sorted(paths.keys() - expected.keys())}")
	hashes = {}
	absent = []
	for name, target in expected.items():
		if name not in paths:
			if target in NO_LCOV:
				absent.append(target)
				continue
			raise ValueError(f"{collector} missing {name} for {target}")
		data = paths[name].read_bytes()
		if not re.search(rb"^SF:.+", data, re.M) or not re.search(rb"^DA:\d+,\d+", data, re.M):
			raise ValueError(f"{collector} empty coverage in {name} for {target}")
		if not data.rstrip().endswith(b"end_of_record") or len(re.findall(rb"^end_of_record\r?$", data, re.M)) != len(re.findall(rb"^SF:", data, re.M)):
			raise ValueError(f"{collector} truncated report {name} for {target}")
		hashes[name] = hashlib.sha256(data).hexdigest()
	return {"commit": commit, "collector": collector, "files": hashes, "no_lcov": absent}


def validate(folder, collector, commit, tests, write=False):
	path = folder / "coverage-manifest.json"
	current = manifest(folder, collector, commit, tests)
	if write:
		path.write_text(json.dumps(current, indent=2) + "\n")
		return
	recorded = json.loads(path.read_text())
	if recorded.get("commit") != commit:
		raise ValueError(f"{collector} stale report: expected {commit}, got {recorded.get('commit')}")
	if recorded != current:
		raise ValueError(f"{collector} coverage files changed after collection")


if __name__ == "__main__":
	parser = argparse.ArgumentParser(description=__doc__)
	parser.add_argument("mode", choices=["record", "verify"])
	parser.add_argument("collector", choices=["rust", "frontend", "shared"])
	parser.add_argument("folder", type=Path)
	parser.add_argument("commit")
	args = parser.parse_args()
	try:
		validate(args.folder, args.collector, args.commit, suites(), args.mode == "record")
	except (ValueError, OSError) as error:
		sys.exit(f"{args.collector} coverage artifact rejected: {error}")
