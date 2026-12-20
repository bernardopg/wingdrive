"""Exercise a disposable WingDrive daemon on Linux. Run from the repository root."""

import argparse
import json
import os
import secrets
import signal
import socket
import sqlite3
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path


@contextmanager
def profile(parent, count, distinct=None):
    with (
        tempfile.TemporaryDirectory(dir=Path.cwd(), prefix=".wing-state-") as home,
        tempfile.TemporaryDirectory(dir=parent, prefix="wing-vectors-") as folder,
        socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as reservation,
    ):
        for _ in range(32):
            instance = "vec" + secrets.token_hex(6 + secrets.randbelow(16))
            port = 6970 + sum(instance.encode()) % 1000
            with socket.socket() as probe:
                if probe.connect_ex(("127.0.0.1", port)) == 0:
                    continue
            # Two profiles may choose the same port before either daemon binds TCP.
            try:
                reservation.bind(("127.0.0.1", port))
            except OSError:
                continue
            break
        else:
            raise RuntimeError("No free test instance port")
        state = Path(home) / "state"
        opts = ["--data-dir", str(state), "--instance", instance]
        env = dict(
            os.environ,
            HOME=home,
            XDG_CONFIG_HOME=home + "/config",
            XDG_CACHE_HOME=home + "/cache",
            XDG_DATA_HOME=home + "/data",
            RUST_LOG="warn",
        )

        def cli(*args):
            return subprocess.check_output(
                ["target/debug/wing", *opts, "--format", "json", *args],
                env=env,
                text=True,
                timeout=150,
            )

        def online():
            with socket.socket() as s:
                return s.connect_ex(("127.0.0.1", port)) == 0

        def start():
            if os.environ.get("WINGDRIVE_SEARCH_VECTORS"):
                env["WINGDRIVE_SEARCH_VECTORS"] = os.environ["WINGDRIVE_SEARCH_VECTORS"]
            if online():
                raise RuntimeError("Test instance port busy")
            with open(Path(home) / "daemon.log", "ab") as log:
                proc = subprocess.Popen(
                    [
                        os.environ.get("WING_BENCH_DAEMON", "target/debug/wing-daemon"),
                        *opts,
                    ],
                    env=env,
                    stdout=log,
                    stderr=log,
                )
            for _ in range(180):
                if proc.poll() is not None:
                    break
                if online():
                    time.sleep(2)
                    if proc.poll() is None and online():
                        return proc
                    break
                time.sleep(0.25)
            stop(proc)
            raise RuntimeError("Test daemon did not start")

        def stop(proc):
            if proc.poll() is None:
                proc.send_signal(signal.SIGINT)
                try:
                    proc.wait(timeout=30)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()
                    raise

        root = Path(folder)
        for i in range(count):
            (root / f"opaque-{i:06}.txt").write_text(
                ("pagamento boleto" if i % 10 == 9 else "guitar")
                + (f" {i:06}" if distinct else (" 000000" if distinct is False else ""))
            )
        yield root, state, cli, start, stop


def benchmark(parent, count):
    with profile(parent, count) as (root, state, cli, start, stop):

        def rss():
            return int(
                Path(f"/proc/{daemon.pid}/status")
                .read_text()
                .split("VmRSS:")[1]
                .split()[0]
            )

        daemon = start()
        try:
            if not json.loads(cli("library", "list")):
                cli("library", "create", "Vectors")
            before = rss()
            cli("search", "files", "invoice", "--mode", "semantic")
            loaded = rss()
            t = time.perf_counter()
            cli("location", "add", str(root), "--name", "Vectors", "--mode", "deep")
            for _ in range(3000):
                loc = json.loads(cli("location", "list"))["locations"][0]
                if loc["file_count"] == count and loc["scan_state"] == "Completed":
                    break
                time.sleep(0.2)
            else:
                raise RuntimeError("Index did not finish")
            index_seconds = time.perf_counter() - t
            args = [
                "search",
                "files",
                "invoice",
                "--location",
                loc["id"],
                "--limit",
                "10",
                "--mode",
            ]
            assert json.loads(cli(*args, "normal"))["total_found"] == 0
            args.append("semantic")
            elapsed = []
            for _ in range(12):
                t = time.perf_counter()
                page = json.loads(cli(*args))
                elapsed.append(round((time.perf_counter() - t) * 1000, 2))
            hits = sum(f["name"].endswith("9") for f in page["files"])
            receipt = json.loads(cli(*args, "--background"))
            job = json.loads(cli("search", "results", receipt["query_id"], "--wait"))[
                "output"
            ]
            assert [f["id"] for f in page["files"]] == [f["id"] for f in job["files"]]
            db = next(state.glob("instances/*/libraries/*/library.db"))
            con = sqlite3.connect(f"{db.as_uri()}?mode=ro", uri=True)
            rows, size, model = con.execute(
                "SELECT count(*),sum(length(embedding)),min(model) FROM search_vectors"
            ).fetchone()
            con.close()
            print(
                json.dumps(
                    {
                        "source": str(parent),
                        "files": count,
                        "index_seconds": round(index_seconds, 3),
                        "index_per_second": round(count / index_seconds),
                        "cold_ms": elapsed[0],
                        "warm_ms": elapsed[1:],
                        "median_ms": statistics.median(elapsed[1:]),
                        "precision_at_10": hits / 10,
                        "found": page["total_found"],
                        "rows": rows,
                        "embedding_bytes": size,
                        "model": model,
                        "rss_kib": [before, loaded, rss()],
                    }
                ),
                flush=True,
            )
            assert rows == count and hits == 10 and page["total_found"] == count // 10
            expected = {f"opaque-{i:06}" for i in range(9, count, 10)}
            all_args = [*args[:-3], "1000", *args[-2:]]
            assert {f["name"] for f in json.loads(cli(*all_args))["files"]} == expected
            stop(daemon)
            daemon = start()
            assert json.loads(cli(*args))["total_found"] == count // 10
            (root / "opaque-000009.txt").write_text("guitar lesson")
            (root / "opaque-000019.txt").unlink()
            (root / "opaque-000029.txt").rename(root / "renamed.txt")
            (root / "added.txt").write_text("pagamento boleto")
            expected.difference_update(
                {"opaque-000009", "opaque-000019", "opaque-000029"}
            )
            expected.update({"added", "renamed"})
            for _ in range(60):
                time.sleep(0.5)
                updated = json.loads(cli(*all_args))
                names = {f["name"] for f in updated["files"]}
                if names == expected:
                    break
            else:
                raise RuntimeError(
                    f"Unexpected page after changes: {len(names)} results"
                )
            print(
                json.dumps(
                    {
                        "restart": True,
                        "edit": True,
                        "delete": True,
                        "rename": True,
                        "create": True,
                        "found": len(names),
                    }
                ),
                flush=True,
            )
        finally:
            stop(daemon)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directories", type=Path, nargs="+")
    parser.add_argument("--count", type=int, default=1000)
    options = parser.parse_args()
    if not 100 <= options.count <= 5000:
        parser.error("Use 100 to 5000 files")
    for directory in options.directories:
        benchmark(directory.resolve(strict=True), options.count)
