#!/usr/bin/env bash
# Run from the repository root on an x86_64 Linux runner.
set -euo pipefail
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

curl --fail --silent --show-error --location --retry 3 \
	https://github.com/rhysd/actionlint/releases/download/v1.7.12/actionlint_1.7.12_linux_amd64.tar.gz \
	-o "$tmp/actionlint.tar.gz"
echo "8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8  $tmp/actionlint.tar.gz" | sha256sum -c -
tar -xzf "$tmp/actionlint.tar.gz" -C "$tmp" actionlint
"$tmp/actionlint"

python3 -m venv "$tmp/venv"
echo 'zizmor==1.33.1 --hash=sha256:49eb92a95347e7da58c3123e4d5b297dbb6fe8ecc328e9db68df14c08e25e151' |
	"$tmp/venv/bin/pip" install --disable-pip-version-check --only-binary=:all: --require-hashes -r /dev/stdin
"$tmp/venv/bin/zizmor" --offline --no-exit-codes --format json-v1 .github > "$tmp/findings.json"

# Keep low-severity notes visible. Block every high or medium severity finding, credential
# persistence and broad secret forwarding without requiring a GitHub write token.
{
	echo '### Workflow security review'
	echo '| Severity | Rule | Findings |'
	echo '| --- | --- | ---: |'
	jq -r 'group_by([.determinations.severity,.ident])[] |
		"| \(.[0].determinations.severity) | \(.[0].ident) | \(length) |"' "$tmp/findings.json"
} | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
jq -r '.[] | [.determinations.severity,.ident,.locations[0].symbolic.key.Local.verbatim_path,
	(.locations[0].concrete.location.start_point.row + 1)] | @tsv' "$tmp/findings.json"
jq -e 'all(.[]; (.determinations.severity == "High" or .determinations.severity == "Medium" or
	.ident == "artipacked" or
	.ident == "secrets-inherit") | not)' "$tmp/findings.json"
