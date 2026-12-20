"""Run directory strategy, restart, rollback and cancellation checks on disposable Linux profiles."""

import argparse
import hashlib
import json
import os
import socket
import threading
import time
from contextlib import contextmanager
from pathlib import Path

from vector_search_bench import profile


def manifest(folder):
    return {p.name: hashlib.sha256(p.read_bytes()).digest() for p in folder.iterdir()}


def populate(root, count, mixed):
    root.mkdir()
    for i in range(count):
        payload = i.to_bytes(4, "little")
        (root / f"{i}.txt").write_bytes(
            payload * (524288 if mixed and i % 20 == 0 else 1024)
        )


def dispatch(cli, src, dst, move=False):
    output = cli(
        "file",
        "copy",
        str(src),
        "--destination",
        str(dst),
        "--method",
        "streaming",
        "--verify-checksum",
        "--overwrite",
        *(["--move-files"] if move else []),
    )
    return json.loads(output[output.index("{") :])["id"]


def status(cli, job):
    return json.loads(cli("job", "info", job))["status"]


def until(check, seconds=180):
    deadline = time.monotonic() + seconds
    while not check():
        if time.monotonic() > deadline:
            raise TimeoutError(check)
        time.sleep(0.03)


@contextmanager
def terminals(state):
    instance = next((state / "instances").iterdir()).name
    port = 6970 + sum(instance.encode()) % 1000
    events = []
    types = ["JobCancelled", "JobCompleted", "JobFailed"]
    with (
        socket.create_connection(("127.0.0.1", port), timeout=180) as sock,
        sock.makefile() as reader,
    ):
        sock.sendall(
            json.dumps({"Subscribe": {"event_types": types, "filter": None}}).encode()
            + b"\n"
        )
        for line in reader:
            if json.loads(line) == "Subscribed":
                break

        def listen():
            for line in reader:
                for name, data in json.loads(line).get("Event", {}).items():
                    if name in types:
                        events.append((data["job_id"], name))

        worker = threading.Thread(target=listen, daemon=True)
        worker.start()
        try:
            yield events
        finally:
            sock.shutdown(socket.SHUT_RDWR)
            worker.join(3)


@contextmanager
def observe_writers(destination):
    # Verification opens a second descriptor to the same partial. Count unique
    # staging names in the flat destination, independently of handle count.
    peak = [0]
    done = threading.Event()

    def sample():
        while not done.wait(0.003):
            paths = set(destination.glob(".wing-part-*"))
            peak[0] = max(peak[0], sum(path.exists() for path in paths))

    thread = threading.Thread(target=sample)
    thread.start()
    try:
        yield peak
    finally:
        done.set()
        thread.join()


def benchmark(count, workers, mixed):
    os.environ["WINGDRIVE_COPY_WORKERS"] = str(workers)
    with profile(Path.cwd(), 0) as (root, _state, cli, start, stop):
        src, dst = root / "input", root / "output"
        populate(src, count, mixed)
        reference = manifest(src)
        browse = root / "browse"
        populate(browse, 25, False)
        daemon = start()
        try:
            samples = []
            t = time.monotonic()
            with observe_writers(dst) as peak:
                job = dispatch(cli, src, dst)
                while status(cli, job) in ("queued", "running", "pending"):
                    begin = time.monotonic()
                    assert (
                        len(json.loads(cli("file", "list", str(browse)))["files"]) == 25
                    )
                    samples.append(round((time.monotonic() - begin) * 1000, 2))
                    if time.monotonic() - t > 300:
                        raise TimeoutError(job)
            assert peak[0] <= workers
            duration = time.monotonic() - t
            assert status(cli, job) == "completed" and manifest(dst) == reference
            rss = int(
                Path(f"/proc/{daemon.pid}/status")
                .read_text()
                .split("VmHWM:")[1]
                .split()[0]
            )
            print(
                json.dumps(
                    {
                        "files": count,
                        "mixed": mixed,
                        "workers": workers,
                        "observed": peak[0],
                        "seconds": round(duration, 3),
                        "peak_kib": rss,
                        "browse_ms": samples,
                    }
                ),
                flush=True,
            )
        finally:
            stop(daemon)


def recovery():
    os.environ["WINGDRIVE_COPY_WORKERS"] = "2"
    with profile(Path.cwd(), 0) as (root, state, cli, start, stop):
        src, dst = root / "input", root / "output"
        populate(src, 1200, True)
        expected = manifest(src)
        daemon = start()
        try:
            job = dispatch(cli, src, dst)
            until(lambda: len(list(dst.glob("*.txt"))) > 10)
            cli("job", "pause", job)
            until(lambda: status(cli, job) == "paused")
            stop(daemon)
            published = {p: p.stat().st_ino for p in dst.glob("*.txt")}
            assert 0 < len(published) < len(expected)
            daemon = start()
            with terminals(state) as events:
                cli("job", "resume", job)
                until(lambda: status(cli, job) == "completed")
                assert manifest(dst) == expected
                assert all(p.stat().st_ino == inode for p, inode in published.items())
                second = root / "second"
                abort = dispatch(cli, src, second)
                until(lambda: len(list(second.glob("*.txt"))) > 5)
                cli("job", "cancel", abort)
                until(lambda: (abort, "JobCancelled") in events, 10)
                time.sleep(0.5)
                assert not list(second.glob(".wing-part-*"))
                for key, kind in [(job, "JobCompleted"), (abort, "JobCancelled")]:
                    found = [name for jid, name in events if jid == key]
                    assert found == [kind], (key, found, events)
                print(
                    json.dumps(
                        {
                            "resumed": len(published),
                            "files": len(expected),
                            "events": [
                                kind for jid, kind in events if jid in (job, abort)
                            ],
                        }
                    ),
                    flush=True,
                )
            target = root / "conflict"
            (target / src.name / "1.txt").mkdir(parents=True)
            failed = dispatch(cli, src, target, True)
            until(lambda: status(cli, failed) in ("completed", "failed"))
            assert manifest(src) == expected and (target / src.name / "1.txt").is_dir()
            assert not list(target.rglob(".wing-part-*"))
            print(json.dumps({"failed_move_preserved": len(expected)}), flush=True)
        finally:
            stop(daemon)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--recovery", action="store_true")
    parser.add_argument("--count", type=int, default=400)
    args = parser.parse_args()
    if args.recovery:
        recovery()
    else:
        for mixed in [False, True]:
            for workers in [1, 2, 4]:
                benchmark(args.count, workers, mixed)
