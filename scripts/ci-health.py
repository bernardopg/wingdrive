"""Summarize the last week of completed Actions runs using read-only API data."""

from collections import defaultdict
from datetime import datetime
import json
from statistics import median
import sys


def report(pages):
	groups = defaultdict(list)
	for page in pages:
		for run in page["workflow_runs"]:
			if run["conclusion"] in (None, "skipped"):
				continue
			groups[run["workflow_id"], run["event"]].append(run)

	print("### Actions over the last seven days")
	print("Elapsed minutes use run start through last update. Cancelled runs count separately.")
	print("| Workflow | Event | Finished | Failed | Cancelled | Median min | Latest failure |")
	print("| --- | --- | ---: | ---: | ---: | ---: | --- |")
	for key, runs in sorted(groups.items()):
		finished = [run for run in runs if run["conclusion"] != "cancelled"]
		failures = [run for run in finished if run["conclusion"] not in ("success", "neutral")]
		minutes = [(datetime.fromisoformat(run["updated_at"]) -
			datetime.fromisoformat(run["run_started_at"])).total_seconds() / 60
			for run in finished if run.get("run_started_at")]
		duration = f"{median(minutes):.1f}" if minutes else "-"
		link = "-"
		if failures:
			last = max(failures, key=lambda run: run["created_at"])
			link = f"[{last['id']}]({last['html_url']})"
		name = (runs[0]["name"] or str(key[0])).replace("|", " ").replace("\n", " ")
		print(f"| {name} | {key[1]} | {len(finished)} | {len(failures)} | "
			f"{len(runs) - len(finished)} | {duration} | {link} |")


if __name__ == "__main__":
	report(json.load(sys.stdin))
