"""Measure background CPU with two disposable daemons competing on the same CPU."""

import json
import os
import subprocess
import sys
from pathlib import Path


def pair(run):
    processes = []
    bench = Path(__file__).with_name("indexing_budget.py")
    for mode in ["normal", "battery"] if run % 2 else ["battery", "normal"]:
        # A shared logical CPU makes both jobs contend without changing host power settings.
        args = [
            "taskset",
            "-c",
            str(max(os.sched_getaffinity(0))),
            sys.executable,
            str(bench),
            "1000",
            "deep",
            "distinct",
            "",
            "1",
        ]
        proc = subprocess.Popen(
            args,
            stdout=subprocess.PIPE,
            text=True,
            env={**os.environ, "WINGDRIVE_BENCH_PRESSURE": mode},
        )
        processes.append((mode, proc))
    rates = {}
    for mode, proc in processes:
        data, _ = proc.communicate()
        if proc.returncode:
            raise RuntimeError(mode)
        trace = json.loads(data)
        start, end = [trace["phases"][p] for p in ["load", "scan"]]
        rates[mode] = (end[2] - start[2]) / (end[0] - start[0])
        print(
            json.dumps(
                {
                    "pair": run,
                    "mode": mode,
                    "start": start,
                    "end": end,
                    "peak": trace["peak"],
                }
            ),
            flush=True,
        )
    return 1 - rates["battery"] / rates["normal"]


if __name__ == "__main__":
    reductions = [pair(i) for i in range(1, 4)]
    print(reductions, file=sys.stderr)
    assert min(reductions) >= 0.5, reductions
