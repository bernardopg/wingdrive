"""Rules of Wingbot's code review: which pull requests it reads and what it may publish."""

import importlib.util
import json
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).resolve().parents[1] / "wingbot" / "review.py"
SPEC = importlib.util.spec_from_file_location("wingbot_review", SCRIPT)
review = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(review)

DIFF = """\
diff --git a/src/a.rs b/src/a.rs
--- a/src/a.rs
+++ b/src/a.rs
@@ -10,3 +10,4 @@ fn a() {
 context
-removed
+added one
+++ added two
 context
diff --git a/gone.txt b/gone.txt
--- a/gone.txt
+++ /dev/null
@@ -1 +0,0 @@
-gone
diff --git a/new file.txt b/new file.txt
--- /dev/null
+++ b/new file.txt\t
@@ -0,0 +1 @@
+only
\\ No newline at end of file
"""


def pull(**changes):
    return {"number": 7, "state": "open", "draft": False, "user": {"type": "User"}, "head": {"sha": "abc"}, **changes}


class Choose(unittest.TestCase):
    def run_event(self, repo="o/r", event="pull_request"):
        return {"repository": {"full_name": "o/r"},
                "workflow_run": {"event": event, "head_sha": "abc", "head_repository": {"full_name": repo}}}

    def comment(self, body="/wingbot review", association="OWNER", **issue):
        return {"repository": {"full_name": "o/r"}, "issue": {"number": 7, "pull_request": {"url": "u"}, **issue},
                "comment": {"body": body, "author_association": association, "user": {"type": "User"}}}

    def test_a_push_to_an_own_branch(self):
        self.assertEqual(review.choose(self.run_event(), lambda _: [pull()])["number"], 7)

    def test_a_push_that_needs_no_review(self):
        for event, found in [
            (self.run_event(repo="fork/r"), pull()), (self.run_event(event="push"), pull()),
            (self.run_event(), pull(draft=True)), (self.run_event(), pull(user={"type": "Bot"})),
            (self.run_event(), pull(head={"sha": "newer"})),
        ]:
            self.assertIsNone(review.choose(event, lambda _, found=found: [found]))

    def test_the_command_is_for_maintainers(self):
        self.assertEqual(review.choose(self.comment(), lambda _: pull(draft=True))["number"], 7)
        for event in (self.comment(association="CONTRIBUTOR"), self.comment(body="/wingbot reviewer"),
                      self.comment(body="see /wingbot review"), self.comment(pull_request=None)):
            self.assertIsNone(review.choose(event, lambda _: pull()))
        self.assertIsNone(review.choose(self.comment(), lambda _: pull(state="closed")))


class Answer(unittest.TestCase):
    def test_lines_that_take_comments(self):
        self.assertEqual(review.commentable(DIFF), {"src/a.rs": {10, 11, 12, 13}, "new file.txt": {1}})

    def finding(self, **changes):
        return {"path": "src/a.rs", "line": 11, "severity": "major", "title": "T", "body": "B", **changes}

    def test_only_what_the_diff_shows_is_kept(self):
        answer = {"summary": "Hi @someone <!-- wingbot -->", "fixed": ["t1", "other"], "findings": [
            self.finding(severity="minor", body="```rust\nlet a"), self.finding(line=16), self.finding(line=40), self.finding(path="src/b.rs")]}
        clean = review.clean(answer, review.commentable(DIFF), ["t1"])
        self.assertEqual([(f["line"], f["severity"]) for f in clean["findings"]], [(13, "major"), (11, "minor")])
        self.assertEqual(clean["fixed"], ["t1"])
        self.assertTrue(clean["findings"][1]["body"].endswith("\n```"))
        self.assertNotIn("@someone", clean["summary"])
        self.assertNotIn("<!--", clean["summary"])

    def check(self, answer):
        with tempfile.TemporaryDirectory() as folder:
            folder = Path(folder)
            (folder / "answer.json").write_text(json.dumps(answer))
            (folder / "diff.txt").write_text(DIFF)
            (folder / "threads.json").write_text("[]")
            review.check(folder)
            return json.loads((folder / "review.json").read_text())

    def test_a_credential_or_an_error_stops_the_review(self):
        good = {"summary": "s", "findings": [], "fixed": []}
        self.assertEqual(self.check({"structured_output": good}), good)
        for answer in ({"structured_output": {**good, "summary": "sk-ant-" + "x" * 20}}, {"is_error": True, "result": "limit"}, {}):
            with self.assertRaises(SystemExit):
                self.check(answer)

    def test_summary(self):
        text = review.summary({"summary": "S.", "findings": [self.finding(), self.finding(severity="minor", title="Small")]}, "a" * 40, 0)
        self.assertTrue(text.startswith(review.MARK))
        self.assertIn("**1 problem to look at**", text)
        self.assertIn("**Small**", text)
        # With no room for another thread, the summary tells the problem.
        self.assertIn("**T**", review.summary({"summary": "S.", "findings": [self.finding()]}, "a" * 40, review.MAX_THREADS))
        self.assertIn("2 earlier threads are", review.summary({"summary": "S.", "findings": []}, "a" * 40, 2))


if __name__ == "__main__":
    unittest.main()
