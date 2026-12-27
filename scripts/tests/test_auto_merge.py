"""Exercise the merge decision without credentials or network access."""

import io
import json
import os
import sys
import unittest
from pathlib import Path
from unittest.mock import patch
from urllib.error import HTTPError

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "release"))
import auto_merge as merge

REPO = "owner/project"
SHA = "1" * 40
RECEIPT = "735ba865-08bc-48e6-b947-b929dc8c6cb7"


def pending(**fields):
    return {
        "status": "pending",
        "details": {"uuid": RECEIPT, "expected_head_sha": SHA, **fields},
    }


class AutoMergeTests(unittest.TestCase):
    def setUp(self):
        self.enterContext(
            patch.dict(
                os.environ,
                GITHUB_REPOSITORY=REPO,
                DEFAULT_BRANCH="main",
                CHECK_TOKEN="checks",
                GH_TOKEN="owner",
            )
        )
        self.run_cmd = self.enterContext(patch.object(merge.subprocess, "run"))
        self.sleep = self.enterContext(patch.object(merge.time, "sleep"))
        self.pr = {
            "state": "open",
            "user": {"login": "owner"},
            "draft": False,
            "base": {"ref": "main"},
            "head": {"sha": SHA, "repo": {"full_name": REPO}},
            "number": 749,
            "stack": {"number": 751},
            "mergeable_state": "clean",
        }
        self.event_run = {
            "event": "pull_request",
            "conclusion": "success",
            "head_sha": SHA,
            "head_branch": "feat/base",
            "head_repository": {"full_name": REPO},
        }
        self.checks("pass", "skipping")

    def checks(self, *buckets):
        proc = self.run_cmd.return_value
        proc.returncode = 0
        proc.stdout = json.dumps(
            [{"workflow": "WingDrive CI", "name": "Rust", "bucket": b} for b in buckets]
            + [
                {
                    "workflow": "Auto-merge",
                    "name": "Enable auto-merge",
                    "bucket": "pending",
                }
            ]
        )

    def test_plain_pr_retains_native_auto_merge(self):
        with patch.object(merge, "api", return_value={**self.pr, "stack": None}) as api:
            merge.main({"pull_request": self.pr})
            self.assertEqual(
                self.run_cmd.call_args.args[0],
                [
                    "gh",
                    "pr",
                    "merge",
                    "749",
                    "-R",
                    REPO,
                    "--auto",
                    "--merge",
                    "--match-head-commit",
                    SHA,
                ],
            )
            merge.process(749, SHA, True)
            self.assertEqual(self.run_cmd.call_count, 1)
            self.assertEqual(api.call_count, 2)

    def test_wingbot_merges_what_it_may_write(self):
        plain = {**self.pr, "stack": None}
        by_bot = {"enabled_by": {"type": "Bot"}}
        code, workflow = [{"filename": "a.rs"}], [{"filename": ".github/workflows/ci.yml"}]
        moved = [{"filename": "a.yml", "previous_filename": ".github/workflows/a.yml"}]
        for pr, files, tokens in [
            (plain, code, ["wingbot"]),
            (plain, workflow, ["owner"]),
            (plain, moved, ["owner"]),
            ({**plain, "auto_merge": by_bot}, code, []),
            # A later push added a workflow: the owner's token takes over.
            ({**plain, "auto_merge": by_bot}, workflow, ["owner", "owner"]),
            ({**plain, "auto_merge": {"enabled_by": {"type": "User"}}}, workflow, []),
        ]:
            self.run_cmd.reset_mock()
            with (
                self.subTest(files=files, tokens=tokens),
                patch.dict(os.environ, WINGBOT_TOKEN="wingbot"),
                patch.object(merge, "api", side_effect=[pr, files]),
            ):
                merge.main({"pull_request": self.pr})
                used = [c.kwargs["env"]["GH_TOKEN"] for c in self.run_cmd.call_args_list]
                self.assertEqual(used, tokens)

    def test_a_push_turns_on_only_what_github_turned_off(self):
        # Never enabled, enabled last, held by a person, dropped by GitHub.
        for nodes, merges in [
            ([], 0),
            ([{}], 0),
            ([{"reasonCode": "disabled_by_user"}], 0),
            ([{"reasonCode": "not_mergeable"}], 1),
        ]:
            self.run_cmd.reset_mock()
            self.run_cmd.return_value.stdout = json.dumps(
                {"data": {"repository": {"pullRequest": {"timelineItems": {"nodes": nodes}}}}}
            )
            with (
                self.subTest(nodes=nodes),
                patch.object(merge, "api", return_value={**self.pr, "stack": None}),
            ):
                merge.main({"action": "synchronize", "pull_request": self.pr})
                calls = [c.args[0][:3] for c in self.run_cmd.call_args_list]
                self.assertEqual(calls.count(["gh", "pr", "merge"]), merges)

    def test_ready_stack_uses_sha_and_verifies_receipt(self):
        with patch.object(
            merge,
            "api",
            side_effect=[
                self.pr,
                pending(),
                {"status": "merged", "details": {"sha": "abc"}},
            ],
        ) as api:
            merge.main({"pull_request": self.pr})
            self.assertEqual(
                api.call_args_list[1].args,
                (
                    "pulls/749/merge-async",
                    {"sha": SHA, "merge_method": "merge", "bypass_rules": False},
                ),
            )
            api.assert_called_with(f"pulls/749/merge-async/{RECEIPT}")
            self.assertEqual(self.run_cmd.call_args.kwargs["env"]["GH_TOKEN"], "checks")

    def test_no_merge_for_ineligible_layer(self):
        for changes in [
            {"draft": True},
            {"state": "closed"},
            {"user": {"login": "other"}},
            {"head": {"sha": SHA, "repo": {"full_name": "fork/project"}}},
            {"base": {"ref": "feat/lower"}},
            {"mergeable_state": "blocked"},
            {"head": {**self.pr["head"], "sha": "new"}},
        ]:
            with (
                self.subTest(changes=changes),
                patch.object(merge, "api", return_value={**self.pr, **changes}) as api,
            ):
                merge.process(749, SHA, False)
                api.assert_called_once_with("pulls/749")
                self.run_cmd.assert_not_called()

    def test_waits_for_optional_checks_too(self):
        for buckets in [
            (),
            ("pass", "fail"),
            ("pass", "cancel"),
            ("pass", "pending"),
            ("skipping",),
        ]:
            self.checks(*buckets)
            with patch.object(merge, "api", return_value=self.pr) as api:
                merge.process(749, SHA, False)
                api.assert_called_once_with("pulls/749")

    def test_resume_reloads_exact_head_and_rechecks_author(self):
        with patch.object(
            merge,
            "api",
            side_effect=[[self.pr], self.pr, {"status": "enqueued", "details": {}}],
        ) as api:
            merge.main({"workflow_run": self.event_run})
            self.assertIn("head=owner%3Afeat%2Fbase", api.call_args_list[0].args[0])
            self.assertEqual(api.call_args.args[0], "pulls/749/merge-async")
        with patch.object(merge, "api", side_effect=[[self.pr], self.pr]) as api:
            merge.main({"workflow_run": {**self.event_run, "head_sha": "old"}})
            self.assertEqual(api.call_count, 2)

    def test_ignores_fork_failed_and_non_pr_runs(self):
        with patch.object(merge, "api") as api:
            for change in [
                {"event": "push"},
                {"conclusion": "failure"},
                {"head_repository": None},
                {"head_repository": {"full_name": "fork/project"}},
            ]:
                merge.main({"workflow_run": {**self.event_run, **change}})
            api.assert_not_called()

    def test_conflict_follows_only_matching_operation(self):
        body = io.BytesIO(json.dumps(pending()).encode())
        conflict = HTTPError("https://api.github.com/", 409, "pending", {}, body)
        with patch.object(merge.urllib.request, "urlopen", side_effect=conflict):
            self.assertEqual(
                merge.api("pulls/749/merge-async", {"sha": SHA}), pending()
            )
        for response in [
            pending(expected_head_sha="other"),
            pending(bypass_rules=True),
            {"status": "failed", "details": {"message": "protected"}},
        ]:
            with (
                patch.object(merge, "api", return_value=response),
                self.assertRaises(RuntimeError),
            ):
                merge.merge_stack(749, SHA)

    def test_pending_is_not_success(self):
        with (
            patch.object(merge, "api", return_value=pending()),
            self.assertRaises(TimeoutError),
        ):
            merge.merge_stack(749, SHA)


if __name__ == "__main__":
    unittest.main()
