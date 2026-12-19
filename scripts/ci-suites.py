"""Run Linux integration binaries from one Cargo build, with bounded concurrency."""

import json
import os
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path
import subprocess
import sys
import tempfile


def binaries(messages):
	result = {}
	for line in messages:
		item = json.loads(line)
		if item["reason"] != "compiler-artifact" or "test" not in item["target"]["kind"]:
			continue
		name = item["target"]["name"]
		if name in result or not item["executable"]:
			raise ValueError(f"Ambiguous test executable for {name}")
		result[name] = (Path(item["executable"]), Path(item["manifest_path"]).parent)
	return result


def run(binary, directory, serial, log):
	# Match Cargo's working directory and shared library lookup for native dependencies.
	env = os.environ.copy()
	env["CARGO_MANIFEST_DIR"] = str(directory)
	env["LD_LIBRARY_PATH"] = os.pathsep.join(filter(None, (
		str(binary.parent), str(binary.parent.parent), env.get("LD_LIBRARY_PATH"),
	)))
	args = [binary]
	if serial:
		args.append("--test-threads=1")
	with log.open("wb") as output:
		return subprocess.run(args, cwd=directory, env=env, stdout=output, stderr=subprocess.STDOUT).returncode


def main(messages, suites):
	targets = binaries(messages)
	# Start the longest suite early. Two binaries leave room for each suite's own threads.
	suites.sort(key=lambda spec: not spec.startswith("transitive_sync_backfill_test"))
	failed = False
	with tempfile.TemporaryDirectory() as tmp, ThreadPoolExecutor(max_workers=2) as pool:
		jobs = {}
		for spec in suites:
			name, _, mode = spec.partition(":")
			log = Path(tmp) / name
			jobs[pool.submit(run, *targets[name], mode == "serial", log)] = log
		for job in as_completed(jobs):
			log = jobs[job]
			status = job.result()
			print(f"Running {log.name} (exit {status})", flush=True)
			print(log.read_text(errors="replace"), flush=True)
			failed |= status != 0
	return int(failed)


if __name__ == "__main__":
	with open(sys.argv[1]) as messages:
		sys.exit(main(messages, sys.argv[2:]))
