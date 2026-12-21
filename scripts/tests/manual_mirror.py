"""Exercise the manual mirror CLI against an isolated Linux daemon."""

import json
import subprocess
import time
from pathlib import Path

from interactive_replay import index, wait_for_index
from vector_search_bench import profile


def main():
    with profile(Path.cwd(), 0) as (root, _, cli, start, stop):
        source, target = root / "source", root / "target"
        source.mkdir()
        target.mkdir()
        (source / "invoice.txt").write_text("new")
        (target / "invoice.txt").write_text("old")
        (target / "extra.txt").write_text("preserve")

        def mirror(*args):
            return json.loads(cli("sync", "mirror", *args))["mirrors"]

        def refused(*args):
            try:
                mirror(*args)
            except subprocess.CalledProcessError:
                return
            raise AssertionError(f"unexpected success: {args}")

        def wait_for_run():
            for _ in range(120):
                row = mirror("status")[0]
                if not row["running"]:
                    return row
                time.sleep(0.25)
            raise AssertionError("Mirror did not finish")

        daemon = start()
        try:
            for path in (source, target):
                index(cli, path, path.name)
                wait_for_index(cli, path.name)
            refused("create", str(source), str(source))
            pair = mirror("create", str(source), str(target))[0]["id"]
            assert not mirror("edit", pair, "false")[0]["use_index_rules"]
            mirror("disable", pair)
            refused("plan", pair)
            mirror("enable", pair)
            old = mirror("plan", pair)[0]["plan"]
            stop(daemon)
            daemon = start()
            row = mirror("status")[0]
            assert row["id"] == pair and not row["use_index_rules"]
            assert (row["source"], row["target"]) == (str(source), str(target))
            refused("confirm", pair, old)
            plan = mirror("plan", pair)[0]["plan"]
            mirror("cancel", pair, plan)
            refused("confirm", pair, plan)
            pending = mirror("plan", pair)[0]
            assert pending["summary"]["replacements"] == 1
            assert pending["summary"]["removals"] == 1
            plan = pending["plan"]
            mirror("confirm", pair, plan, "--remove-target-only")
            row = wait_for_run()
            assert (
                row["generation"] == 1 and row["history"][0]["status"] == "verified"
            ), row
            assert (target / "invoice.txt").read_text() == "new"
            assert not (target / "extra.txt").exists()
            refused("confirm", pair, plan)
            repeat = mirror("plan", pair)[0]
            assert (
                repeat["summary"]["bytes_to_copy"] == repeat["summary"]["removals"] == 0
            )
            mirror("cancel", pair, repeat["plan"])
            receipt = row["history"][0]["receipt"]
            restored = mirror("recover", pair, receipt)[0]["history"][0]
            assert restored["status"] == "restored"
            assert (restored["copied"], restored["removed"], restored["bytes"]) == (
                1,
                1,
                3,
            )
            assert (target / "invoice.txt").read_text() == "old"
            assert (target / "extra.txt").read_text() == "preserve"

            # Keep the operation open long enough to cancel from a second process.
            with (source / "large.bin").open("wb") as large:
                large.truncate(128 * 1024 * 1024)
            plan = mirror("plan", pair)[0]["plan"]
            assert mirror("confirm", pair, plan, "--remove-target-only")[0]["running"]
            mirror("cancel", pair, plan)
            cancelled = wait_for_run()
            assert cancelled["generation"] == 1 and "cancelled" in cancelled["error"], (
                cancelled
            )
            assert not (target / "large.bin").exists()
            assert (target / "extra.txt").read_text() == "preserve"
            (source / "large.bin").unlink()

            # Run as an unprivileged Linux user. Publishing a new file must fail
            # before the daemon moves any destination-only file into retention.
            (source / "locked").mkdir()
            (source / "locked" / "new.txt").write_text("cannot promote")
            locked = target / "locked"
            locked.mkdir()
            locked.chmod(0o555)
            try:
                plan = mirror("plan", pair)[0]["plan"]
                mirror("confirm", pair, plan, "--remove-target-only")
                failed = wait_for_run()
                assert failed["generation"] == 1 and failed["history"][0][
                    "status"
                ].startswith("failed:"), failed
                assert not (locked / "new.txt").exists()
                assert (target / "extra.txt").read_text() == "preserve"
            finally:
                locked.chmod(0o755)
            assert mirror("remove", pair) == []
            assert (source / "invoice.txt").read_text() == "new"
            assert (target / "invoice.txt").read_text() == "old"
            print("Manual mirror restart, approval, repeat, restore and unlink passed")
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
