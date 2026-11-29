#!/usr/bin/env python3
"""Summarize CLI production lines from an LCOV report.

Applies the rules of coverage-report.py (no `#[cfg(test)]` items, no test
module files such as the `args/matrix.rs` matrices) to the `apps/cli/` files
of one report. This is a focused diagnostic, not the full multi-suite CI
coverage report.
"""

import importlib.util
import json
import sys
from pathlib import Path

SCRIPT = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("coverage_report", SCRIPT / "coverage-report.py")
report = importlib.util.module_from_spec(spec)
spec.loader.exec_module(report)


def main() -> None:
    if len(sys.argv) != 2:
        raise SystemExit("Usage: coverage-cli-production.py <report.lcov>")
    lines = report.drop_rust_test_code(report.merge([sys.argv[1]]))
    files = {path: counts for path, counts in lines.items() if path.startswith("apps/cli/")}
    print(json.dumps(report.stats(files), indent=2))


if __name__ == "__main__":
    main()
