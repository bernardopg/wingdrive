#!/usr/bin/env bash
# Each file needs a fresh process because Bun module mocks survive across suites.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

while read -r file; do
	bun test "$file"
done < scripts/ci-frontend-tests.txt
