"""Kill a disposable Linux daemon during verification and inspect both databases."""

import hashlib
import json
import sqlite3
import time
from pathlib import Path

from interactive_replay import wait_for_index
from vector_search_bench import profile


def one(path, query, *args):
    with sqlite3.connect(f"{path.as_uri()}?mode=ro", uri=True) as db:
        db.row_factory = sqlite3.Row
        rows = db.execute(query, args).fetchall()
        assert len(rows) == 1, len(rows)
        return dict(rows[0])


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    with profile(Path.cwd(), 0) as (root, state, cli, start, stop):
        source = root / "source"
        source.mkdir()
        original = source / "receipt-probe.txt"
        with original.open("wb") as stream:
            stream.write(b"private canary token=do-not-record")
            stream.truncate(64 * 1024**2)
        expected = digest(original)
        daemon = start()
        try:
            cli(
                "location", "add", str(source), "--name", "Receipt", "--mode", "content"
            )
            wait_for_index(cli, "Receipt")
            entry = json.loads(cli("search", "files", "receipt-probe"))["files"][0][
                "id"
            ]
            db = next(state.glob("instances/*/libraries/*/library.db"))
            jobs = db.with_name("jobs.db")
            for outcome in ("verified", "recovered", "ambiguous", "missing"):
                folder = root / outcome
                folder.mkdir()
                target = folder / original.name
                job = json.loads(cli("sync", "fetch", entry, str(folder), "--apply"))[
                    "id"
                ]

                def receipt(job=job):
                    return one(jobs, "SELECT * FROM verified_copy WHERE job_id=?", job)

                deadline = time.monotonic() + 90
                while not target.exists():
                    if time.monotonic() > deadline:
                        raise TimeoutError(outcome)
                    time.sleep(0.002)

                if outcome == "verified":
                    while receipt()["outcome"] is None:
                        if time.monotonic() > deadline:
                            raise TimeoutError(outcome)
                        time.sleep(0.05)
                    stop(daemon)
                else:
                    daemon.kill()
                    daemon.wait(timeout=10)
                    pending = receipt()
                    assert pending["outcome"] is None and not pending["published"]
                    assert pending["expected"] == digest(target) == expected
                    if outcome == "ambiguous":
                        target.write_bytes(b"external edit")
                    elif outcome == "missing":
                        target.unlink()

                before = digest(target) if target.exists() else None
                for _ in range(2):
                    daemon = start()
                    row = receipt()
                    assert row["outcome"] == outcome and row["published"], row
                    assert row["destination"] is None and row["expected"] == expected
                    audit = one(
                        db, "SELECT * FROM audit_log WHERE uuid=?", row["operation"]
                    )
                    assert audit["job_id"] == job
                    assert json.loads(audit["targets"]) == {
                        "approval": "create",
                        "revision": row["revision"],
                    }
                    assert json.loads(audit["result_payload"])["outcome"] == outcome
                    success = outcome in ("verified", "recovered")
                    status = "completed" if success else "failed"
                    assert audit["status"] == status
                    assert json.loads(cli("job", "info", job))["status"] == status
                    assert (digest(target) if target.exists() else None) == before
                    assert digest(original) == expected
                    for marker in (
                        "private canary",
                        "do-not-record",
                        str(root),
                        original.name,
                    ):
                        assert marker not in json.dumps([row, audit])
                    if not _:
                        first = row, audit
                        stop(daemon)
                    else:
                        assert first == (row, audit)
                print(outcome, row["operation"], status, flush=True)
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
