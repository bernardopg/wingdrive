"""Replay scheduled mirrors with a disposable Linux daemon and a controlled deadline."""

import hashlib
import json
import subprocess
import time
from pathlib import Path

from interactive_replay import index, wait_for_index
from vector_search_bench import profile


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def eventually(check):
    for _ in range(240):
        result = check()
        if result:
            return result
        time.sleep(0.1)
    raise AssertionError(f"Timed out waiting for {check}")


def main():
    with profile(Path.cwd(), 0) as (root, state, cli, start, stop):
        a, b = root / "source", root / "target"
        a.mkdir()
        b.mkdir()
        left, right = a / "shared", b / "shared"
        left.write_bytes(b"original")
        extra = b / "extra"
        extra.write_bytes(b"never remove")
        daemon = start()
        try:

            def mirror(*args):
                return json.loads(cli("sync", "mirror", *args))["mirrors"][0]

            def idle():
                row = mirror("status")
                return row if not row["running"] else None

            def refused(*args):
                try:
                    mirror(*args)
                except subprocess.CalledProcessError:
                    return
                raise AssertionError(f"unexpected success {args}")

            def restart(due=True):
                nonlocal daemon
                stop(daemon)
                if due:
                    (policy,) = state.rglob("mirror-policies.json")
                    saved = json.loads(policy.read_text())
                    saved[pair]["view"]["next_at"] = int(time.time()) - 3600
                    policy.write_text(json.dumps(saved))
                daemon = start()

            for folder in (a, b):
                index(cli, folder, folder.name)
                wait_for_index(cli, folder.name)
            pair = mirror("create", str(a), str(b))["id"]
            refused("schedule", pair, "1")
            mirror("edit", pair, "false")
            plan = mirror("plan", pair)["plan"]
            mirror("confirm", pair, plan)
            first = eventually(idle)
            assert first["generation"] == 1 and first["verified_bytes"] == 8, first
            refused("schedule", pair, "1441")
            assert mirror("schedule", pair, "15")["policy"]["minutes"] == 15
            mirror("disable", pair)
            stop(daemon)
            for n in range(20):
                (a / f"item-{n}").write_bytes(b"new")
            restart()
            assert idle()["generation"] == 1
            mirror("enable", pair)
            stop(daemon)
            detached = root / "detached"
            b.rename(detached)
            b.mkdir()
            restart()
            assert idle()["policy"]["outcome"] == "deferred"
            assert not list(b.iterdir())
            stop(daemon)
            b.rmdir()
            detached.rename(b)
            restart()
            second = eventually(
                lambda: r if (r := idle()) and r["generation"] == 2 else None
            )
            assert second["verified_bytes"] == 68 and len(second["history"]) == 2, (
                second
            )
            assert second["policy"]["automatic"] and extra.exists()
            refused("confirm", pair, plan, "--remove-target-only")
            restart()
            assert idle()["generation"] == 2
            stop(daemon)
            left.write_bytes(b"source edit")
            right.write_bytes(b"destination edit")
            before = digest(left), digest(right)
            restart()
            pending = eventually(
                lambda: idle() and mirror("status")["policy"]["conflicts"]
            )
            assert pending[0]["source"] != pending[0]["target"]
            plan = mirror("plan", pair)["plan"]
            mirror("cancel", pair, plan)
            restart(False)
            assert idle()["policy"]["conflicts"] == pending
            assert (digest(left), digest(right)) == before
            reviewed = mirror("plan", pair)
            plan = reviewed["plan"]
            mirror("confirm", pair, plan)
            resolved = eventually(idle)
            assert (
                resolved["generation"] == 3 and not resolved["policy"]["conflicts"]
            ), resolved
            slot = reviewed["policy"]["conflicts"][0]["slot"]
            retained = b / f".wing-undo-mirror-{plan}" / f"old-{slot}"
            assert (digest(right), digest(retained)) == before
            restored = mirror("recover", pair, plan)
            assert restored["policy"]["minutes"] == 0
            assert (digest(left), digest(right)) == before and extra.exists()

            # Start from equal files and interrupt a real scheduled write.
            right.write_bytes(left.read_bytes())
            reviewed = mirror("plan", pair)
            mirror("confirm", pair, reviewed["plan"])
            base = eventually(idle)
            mirror("schedule", pair, "15")
            stop(daemon)
            with (a / "large").open("wb") as f:
                f.truncate(256 * 1024 * 1024)
            # Leave time for the helper to return before interrupting the writer.
            (policy,) = state.rglob("mirror-policies.json")
            saved = json.loads(policy.read_text())
            saved[pair]["view"]["next_at"] = int(time.time()) + 6
            policy.write_text(json.dumps(saved))
            daemon = start()
            pending_file = policy.parent / "mirror-journal" / "pending.json"
            eventually(pending_file.exists)
            daemon.kill()
            daemon.wait()
            daemon = start()
            interrupted = idle()
            assert (
                interrupted["recovery_required"]
                and interrupted["policy"]["minutes"] == 0
            ), interrupted
            refused("confirm", pair, plan, "--remove-target-only")
            mirror("recover", pair)
            refused("recover", pair)
            current = idle()
            assert current["generation"] == base["generation"]
            assert current["verified_bytes"] == base["verified_bytes"]
            assert not (b / "large").exists() and extra.exists()
            assert digest(left) == digest(right)
            (a / "large").unlink()
            (a / "aa-first").write_bytes(b"first")
            (a / "locked").mkdir()
            (a / "locked" / "last").write_bytes(b"last")
            locked = b / "locked"
            locked.mkdir()
            locked.chmod(0o555)
            try:
                restart(False)
                plan = mirror("plan", pair)["plan"]
                mirror("confirm", pair, plan)
                failed = eventually(idle)
                assert failed["policy"]["outcome"] == "failed", failed
                assert failed["verified_bytes"] == base["verified_bytes"]
                assert not (b / "aa-first").exists()
            finally:
                locked.chmod(0o755)
            retry = mirror("plan", pair)
            mirror("confirm", pair, retry["plan"])
            final = eventually(idle)
            assert final["verified_bytes"] == base["verified_bytes"] + 9, final
            assert (
                final["history"][0]["bytes"] == 9 and final["history"][1]["bytes"] == 0
            )
            assert final["history"][0]["elapsed_ms"] >= 0
            assert extra.exists()
            print(
                "Schedule pause, catch-up, conflict retention, restore and interrupted recovery passed"
            )
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
