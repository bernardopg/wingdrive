"""Replay a reviewed exclusion, watcher updates and restart on a disposable library."""

import json
import sqlite3
import time
from pathlib import Path

from background_search_bench import client
from interactive_replay import index, wait_for_index
from vector_search_bench import profile


def wait(probe):
    for _ in range(240):
        if result := probe():
            return result
        time.sleep(0.25)
    raise TimeoutError(probe)


def main():
    with profile(Path.cwd(), 0) as (root, state, cli, start, stop):
        source = root / "ledger.tmp"
        source.write_text("original")
        (root / "keep.txt").write_text("visible")
        daemon = start()
        try:
            library = json.loads(cli("library", "list"))[0]
            port = 6970 + sum(Path(library["path"]).parents[1].name.encode()) % 1000
            rpc, _, _ = client(port, library["id"])
            index(cli, root, "Review")
            loc = wait_for_index(cli, "Review")
            db = next(state.glob("instances/*/libraries/*/library.db"))

            def names():
                with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as conn:
                    return {row[0] for row in conn.execute("SELECT name FROM entries")}

            def history(patterns=None, before=None):
                return rpc(
                    "query:locations.scanHistory",
                    {"location_id": loc, "patterns": patterns, "before": before},
                )

            def apply(patterns, token):
                return rpc(
                    "action:locations.applyExclusions.input",
                    {"location_id": loc, "patterns": patterns, "token": token},
                )

            def completed(job, expected=("completed",)):
                def result():
                    return next(
                        (
                            s
                            for s in history()["scans"]
                            if s["job"] == job and s["finished"]
                        ),
                        None,
                    )

                row = wait(result)
                assert row["status"] in expected, row
                return row

            assert {"ledger", "keep"} <= names()
            page = history(["*.tmp"])
            assert page["local"] and page["readable"] and page["scans"], page
            review = page["review"]
            assert review["matches"] == 1 and review["examples"] == ["ledger.tmp"], (
                review
            )
            assert "ledger" in names()
            try:
                apply(["*.txt"], review["token"])
            except RuntimeError as error:
                assert "Review expired" in str(error), error
            else:
                raise AssertionError("changed review accepted")
            completed(apply(["*.tmp"], review["token"])["job_id"])
            assert "ledger" not in names() and "keep" in names(), names()
            assert source.read_text() == "original"
            print(
                "review, stale approval, index-only reconciliation passed", flush=True
            )
            (root / "blocked.tmp").write_text("ignored")
            (root / "allowed.txt").write_text("watched")
            wait(lambda: "allowed" in names())
            assert "blocked" not in names()
            stop(daemon)
            (root / "offline.tmp").write_text("excluded during recovery")
            (root / "offline.txt").write_text("added during recovery")
            daemon = start()
            page = history()
            assert len(page["scans"]) >= 2, page
            assert "ledger" not in names()
            recovery = rpc(
                "action:locations.triggerStaleDetection.input", {"location_id": loc}
            )
            completed(recovery["job_id"])
            assert "offline" in names()
            with sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True) as conn:
                assert conn.execute(
                    "SELECT extension FROM entries WHERE name='offline'"
                ).fetchall() == [("txt",)]
            print("live watcher, recovery and restart passed", flush=True)
            completed(apply([], history([])["review"]["token"])["job_id"])
            assert {"ledger", "blocked", "keep", "allowed"} <= names(), names()
            for _ in range(9):
                completed(
                    rpc(
                        "action:locations.rescan.input",
                        {"location_id": loc, "full_rescan": False},
                    )["job_id"]
                )
            newest = history()
            older = history(before=newest["next"])
            assert len(newest["scans"]) == 10 and older["scans"]
            assert min(s["id"] for s in newest["scans"]) > max(
                s["id"] for s in older["scans"]
            )
            print("undo, rescan and stable pagination passed", flush=True)
            folder = root / "locked"
            folder.mkdir()
            (folder / "protected.txt").write_text("preserve")
            wait(lambda: "protected" in names())
            folder.chmod(0)
            try:
                patterns = ["*.tmp"]
                completed(
                    apply(patterns, history(patterns)["review"]["token"])["job_id"],
                    ("failed", "partial"),
                )
                assert "protected" in names(), names()
                print("incomplete walk preserved entries", flush=True)
            finally:
                folder.chmod(0o700)
            completed(apply(["*"], history(["*"])["review"]["token"])["job_id"])
            assert "keep" not in names(), names()
            assert source.read_text() == "original"
            print("excluding every entry passed", flush=True)
            empty = root.parent / (root.name + "-empty")
            empty.mkdir()
            try:
                index(cli, empty, "Empty")
                loc = wait_for_index(cli, "Empty")
                first = history()["scans"][0]
                assert first["status"] == "completed" and first["files"] == 0, first
                empty.chmod(0)
                assert not history()["readable"]
                job = rpc(
                    "action:locations.rescan.input",
                    {"location_id": loc, "full_rescan": False},
                )
                completed(job["job_id"], ("failed", "partial"))
                print("empty and unreadable scans distinguished", flush=True)
            finally:
                empty.chmod(0o700)
                empty.rmdir()
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
