"""Compare indexed foreground work in a fresh local Linux library."""

import argparse
import json
import time
from pathlib import Path

from background_search_bench import client, elapsed
from vector_search_bench import profile


def payload(term, mode, location):
    return {
        "query": term,
        "mode": mode,
        "scope": {"Location": {"location_id": location}},
        "filters": {"file_types": ["txt"]},
        "sort": {"field": "Relevance", "direction": "Desc"},
        "pagination": {"limit": 50, "offset": 0},
    }


def index(cli, root, name):
    cli("location", "add", str(root), "--name", name, "--mode", "deep")


def location(cli, name):
    return next(
        x for x in json.loads(cli("location", "list"))["locations"] if x["name"] == name
    )


def wait_for_index(cli, name):
    for _ in range(1800):
        item = location(cli, name)
        if item["scan_state"] == "Completed":
            return item["id"]
        time.sleep(0.25)
    raise TimeoutError(name)


def compare(direct, search, loc, runs):
    for label, query, mode in [
        ("literal", "ledger", "Fast"),
        ("substring", "edge", "Normal"),
        ("related", "invoice", "Semantic"),
    ]:
        request = payload(query, mode, loc)
        expected = {
            f"ledger-{i}" if i < 20 else f"opaque-{i}"
            for i in (range(0, 300, 10) if label == "related" else range(20))
        }
        samples = []
        for i in range(runs):
            if i % 2:
                result, measured = search(request)
                ref, measured["direct"] = direct(request)
            else:
                ref, ms = direct(request)
                result, measured = search(request)
                measured["direct"] = ms
            assert ref["total_found"] == result["total_found"] == len(expected), (
                label,
                result["total_found"],
            )
            assert {f["name"] for f in result["files"]} == expected, label
            assert ref["facets"] == result["facets"], label
            assert [f["id"] for f in ref["files"]] == [
                f["id"] for f in result["files"]
            ], label
            samples.append(measured)
        print(
            json.dumps(
                {
                    "query": label,
                    "total": ref["total_found"],
                    "samples_ms": samples,
                    "facets": ref["facets"],
                }
            ),
            flush=True,
        )


def replay(cli, rpc, daemon, folder, loc, runs, active):
    proc = Path(f"/proc/{daemon.pid}")

    def measure():
        counters = dict(
            line.split(": ") for line in (proc / "io").read_text().splitlines()
        )
        return (
            int(counters["read_bytes"]),
            int(counters["write_bytes"]),
            int((proc / "status").read_text().split("VmRSS:")[1].split()[0]),
        )

    samples = []
    t = time.monotonic()
    before = measure()
    for _ in range(runs):
        start = time.monotonic()
        files = json.loads(cli("file", "list", str(folder), "--limit", "25"))["files"]
        assert len(files) == 25
        browse = elapsed(start)
        receipt = rpc(
            "action:search.start.input", {"search": payload("invoice", "Semantic", loc)}
        )
        key = {"query_id": receipt["query_id"]}
        start = time.monotonic()
        cancelled = rpc("action:search.cancel.input", key)["cancelled"]
        terminal = rpc("query:search.results", key)["phase"]
        assert (cancelled and terminal == "Cancelled") or (
            not cancelled and terminal == "Complete"
        ), terminal
        samples.append([browse, elapsed(start), terminal, measure()[2]])
    end = measure()
    if active:
        assert location(cli, "Load")["scan_state"] != "Completed", "increase --load"
    print(
        json.dumps(
            {
                "indexing": active,
                "seconds": round(time.monotonic() - t, 3),
                "read_bytes": end[0] - before[0],
                "written_bytes": end[1] - before[1],
                "samples": samples,
            }
        ),
        flush=True,
    )


def run(runs, load):
    with profile(Path.cwd(), 0) as (root, _state, cli, start, stop):
        folder = root / "interactive"
        folder.mkdir()
        for i in range(300):
            name = f"ledger-{i}" if i < 20 else f"opaque-{i}"
            (folder / f"{name}.txt").write_text(
                "pagamento boleto" if i % 10 == 0 else "guitar"
            )
        busy = root / "load"
        busy.mkdir()
        for i in range(load):
            (busy / f"{i}.txt").write_text(f"music {i}")
        daemon = start()
        try:
            lib = json.loads(cli("library", "list"))[0]
            instance = Path(lib["path"]).parents[1].name
            rpc, direct, search = client(
                6970 + sum(instance.encode()) % 1000, lib["id"]
            )
            index(cli, folder, "Interactive")
            loc = wait_for_index(cli, "Interactive")
            compare(direct, search, loc, runs)
            replay(cli, rpc, daemon, folder, loc, runs, False)
            index(cli, busy, "Load")
            replay(cli, rpc, daemon, folder, loc, runs, True)
            wait_for_index(cli, "Load")
        finally:
            stop(daemon)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--runs", type=int, default=20)
    parser.add_argument("--load", type=int, default=2000)
    opts = parser.parse_args()
    run(opts.runs, opts.load)
