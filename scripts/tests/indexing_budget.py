"""Linux daemon benchmark. Emit append-only JSON lines, one per fresh profile."""

import hashlib
import json
import os
import sys
import threading
import time
from datetime import datetime
from pathlib import Path

from vector_search_bench import profile


def run(count, mode, distinct, model, idle, interactive=False, passive=False):
    if model:
        os.environ["WINGDRIVE_SEARCH_VECTORS"] = model
    else:
        os.environ.pop("WINGDRIVE_SEARCH_VECTORS", None)
    with profile(Path.cwd(), count, distinct) as (root, state, cli, start, stop):
        daemon = start()
        path = Path(f"/proc/{daemon.pid}")
        samples = []

        def sample():
            status = (path / "status").read_text()
            io = dict(
                line.split(": ") for line in (path / "io").read_text().splitlines()
            )
            return [
                round(time.monotonic() - origin, 3),
                int(status.split("VmRSS:")[1].split()[0]),
                sum(map(int, (path / "stat").read_text().split()[13:15]))
                / os.sysconf("SC_CLK_TCK"),
                int(io["read_bytes"]),
                int(io["rchar"]),
            ]

        wall = time.time()
        origin = time.monotonic()
        done = threading.Event()

        def monitor():
            while not done.wait(0.1):
                samples.append(sample())

        thread = threading.Thread(target=monitor)
        thread.start()
        try:
            if not json.loads(cli("library", "list")):
                cli("library", "create", "Budget")
            phases = {"ready": sample()}

            def query(kind):
                return json.loads(
                    cli("search", "files", "invoice", "--mode", kind, "--limit", "10")
                )

            query("semantic")
            phases["load"] = sample()
            cli("location", "add", str(root), "--name", "Budget", "--mode", mode)
            latencies = []
            # Repeated location.list RPCs consume daemon CPU even during sleeps.
            # Observe the job log locally in background-only runs.
            if passive:
                if mode != "deep" or interactive:
                    raise ValueError("passive sampling requires a background deep scan")
                while time.monotonic() - origin < 7200:
                    if any(
                        b"Content identification complete:" in path.read_bytes()[-8192:]
                        for path in state.glob("instances/*/libraries/*/logs/*.log")
                    ):
                        break
                    time.sleep(0.1)
                else:
                    raise TimeoutError("missing job completion")
            while time.monotonic() - origin < 7200:
                loc = json.loads(cli("location", "list"))["locations"][0]
                if loc["file_count"] == count and loc["scan_state"] == "Completed":
                    break
                if interactive:
                    t = time.monotonic()
                    query("normal")
                    latencies.append(round((time.monotonic() - t) * 1000, 2))
                time.sleep(0.5)
            else:
                raise TimeoutError(loc)
            phases["scan"] = sample()
            for key in ("fill", "warm"):
                query("semantic")
                phases[key] = sample()
            time.sleep(idle)
            phases["idle"] = sample()
            boundaries = {}
            for log in state.glob("instances/*/libraries/*/logs/*.log"):
                for line in log.read_text(errors="replace").splitlines():
                    for phase, marker in (
                        ("discovery", "Discovery phase starting"),
                        ("processing", "Processing phase starting"),
                        ("aggregation", "Starting directory size aggregation phase"),
                        ("content", "Content identification phase starting"),
                        ("linked", "Content identification complete:"),
                    ):
                        if marker in line:
                            offset = (
                                datetime.fromisoformat(line[1:24]).timestamp() - wall
                            )
                            boundaries[phase] = min(
                                samples + [phases["load"]],
                                key=lambda point: abs(point[0] - offset),
                            )
            print(
                json.dumps(
                    {
                        "count": count,
                        "mode": mode,
                        "distinct": distinct,
                        "model": hashlib.sha256(Path(model).read_bytes()).hexdigest()
                        if model
                        else None,
                        "phases": phases,
                        "boundaries": boundaries,
                        "samples": samples[::10],
                        "peak": max(point[1] for point in samples),
                        "queries": latencies,
                    }
                ),
                flush=True,
            )
        finally:
            done.set()
            thread.join()
            stop(daemon)


if __name__ == "__main__":
    run(
        int(sys.argv[1]),
        sys.argv[2],
        sys.argv[3] == "distinct",
        sys.argv[4] or None,
        int(sys.argv[5]),
        "interactive" in sys.argv,
        "passive" in sys.argv,
    )
