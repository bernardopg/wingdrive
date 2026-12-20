"""Measure background CPU with two disposable daemons competing on the same CPU."""

import argparse
import json
import os
import subprocess
import sys
from pathlib import Path


def pair(run, poll, cpu):
    processes = []
    bench = Path(__file__).with_name("indexing_budget.py")
    for mode in ["normal", "battery"] if run % 2 else ["battery", "normal"]:
        # A shared logical CPU makes both jobs contend without changing host power settings.
        args = [
            "taskset",
            "-c",
            str(cpu),
            sys.executable,
            str(bench),
            "1000",
            "deep",
            "distinct",
            "",
            "1",
        ]
        if not poll:
            args.append("passive")
        proc = subprocess.Popen(
            args,
            stdout=subprocess.PIPE,
            text=True,
            env={**os.environ, "WINGDRIVE_BENCH_PRESSURE": mode},
        )
        processes.append((mode, proc))
    # Drain both children even if one failed, so their profiles are removed.
    results = [(mode, proc, proc.communicate()[0]) for mode, proc in processes]
    rates = {}
    for mode, proc, data in results:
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
                    "cpu": cpu,
                    "start": start,
                    "end": end,
                    "peak": trace["peak"],
                }
            ),
            flush=True,
        )
    return 1 - rates["battery"] / rates["normal"]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--poll",
        action="store_true",
        help="Include foreground location.list RPCs every half second",
    )
    parser.add_argument(
        "--pair",
        type=int,
        choices=(1, 2, 3),
        help="Run only one pair, for isolated parallel trials",
    )
    options = parser.parse_args()
    trials = [options.pair] if options.pair else range(1, 4)
    reductions = [pair(i, options.poll, max(os.sched_getaffinity(0))) for i in trials]
    print(reductions, file=sys.stderr)
    assert min(reductions) >= 0.5, reductions
