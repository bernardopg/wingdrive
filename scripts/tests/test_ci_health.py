import json
from pathlib import Path
import subprocess
import sys
import unittest


class HealthReportTests(unittest.TestCase):
	def test_counts_across_pages_and_separates_triggers(self):
		def run(number, result, minutes, event="push"):
			return dict(id=number, workflow_id=1, name="CI", event=event, conclusion=result,
				created_at=f"2026-12-{number:02}T01:00:00Z", run_started_at="2026-12-01T01:00:00Z",
				updated_at=f"2026-12-01T01:{minutes:02}:00Z", html_url=f"https://example.org/{number}")

		pages = [
			{"workflow_runs": [run(5, "failure", 10), run(4, "cancelled", 50)]},
			{"workflow_runs": [run(3, "success", 2), run(2, "skipped", 8), run(1, "failure", 5, "schedule")]},
		]
		script = Path(__file__).resolve().parents[1] / "ci-health.py"
		report = subprocess.check_output([sys.executable, script], input=json.dumps(pages), text=True)
		self.assertIn("| CI | push | 2 | 1 | 1 | 6.0 | [5]", report)
		self.assertIn("| CI | schedule | 1 | 1 | 0 | 5.0 | [1]", report)
