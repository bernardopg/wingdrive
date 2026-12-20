"""Compare direct and background search on a disposable local WingDrive instance.

Supply its TCP port, library UUID and two indexed location UUIDs. Each location
should contain one ledger-*.txt file per folder alongside invoice-*.txt files.
Run only on test libraries. This script neither creates nor deletes files.
"""

import argparse
import json
import socket
import statistics
import time
import uuid


def elapsed(start):
    return round((time.perf_counter() - start) * 1000, 2)


def client(port, library):
    def rpc(method, payload):
        kind = "Query" if method.startswith("query:") else "Action"
        message = {
            kind: {
                "method": method,
                "library_id": str(library),
                "payload": payload,
            }
        }
        with socket.create_connection(("127.0.0.1", port), timeout=90) as stream:
            stream.sendall(json.dumps(message).encode() + b"\n")
            answer = json.loads(stream.makefile().readline())
            if "JsonOk" not in answer:
                raise RuntimeError(str(answer)[:300])
            return answer["JsonOk"]

    def search(payload):
        start = time.perf_counter()
        receipt = rpc("action:search.start.input", {"search": payload})
        dispatch = elapsed(start)
        first = None
        revision = None
        while True:
            snapshot = rpc(
                "query:search.results",
                {"query_id": receipt["query_id"], "after": revision},
            )
            revision = snapshot["revision"]
            if snapshot["phase"] in ("Cancelled", "Failed"):
                raise RuntimeError(snapshot["error"] or snapshot["phase"])
            if snapshot["output"] is not None and first is None:
                first = elapsed(start)
            if snapshot["phase"] == "Complete":
                page = snapshot["output"]
                assert page["search_id"] == receipt["query_id"]
                return page, {
                    "dispatch": dispatch,
                    "first": first,
                    "final": elapsed(start),
                }

    def direct(payload):
        start = time.perf_counter()
        page = rpc("query:search.files", payload)
        return page, elapsed(start)

    return rpc, direct, search


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("port", type=int)
    parser.add_argument("library", type=uuid.UUID)
    parser.add_argument("nvme", type=uuid.UUID)
    parser.add_argument("usb", type=uuid.UUID)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()

    rpc, direct, search = client(args.port, args.library)

    for name, location in [("nvme", args.nvme), ("usb", args.usb), ("library", None)]:
        payload = {
            "query": "ledger",
            "scope": {"Location": {"location_id": str(location)}}
            if location
            else "Library",
            "mode": "Normal",
            "filters": {"file_types": ["txt"]},
            "sort": {"field": "Relevance", "direction": "Desc"},
            "pagination": {"limit": 50, "offset": 0},
        }
        samples = []
        for run in range(args.runs):
            if run % 2:
                result, sample = search(payload)
                reference, sample["direct"] = direct(payload)
            else:
                reference, duration = direct(payload)
                result, sample = search(payload)
                sample["direct"] = duration
            assert result["total_found"] == reference["total_found"] > 0
            assert result["facets"] == reference["facets"]
            assert [f["id"] for f in result["files"]] == [
                f["id"] for f in reference["files"]
            ]
            samples.append(sample)
        print(
            json.dumps(
                {
                    "scope": name,
                    "total": result["total_found"],
                    "samples_ms": samples,
                    "median_ms": {
                        key: statistics.median(s[key] for s in samples)
                        for key in samples[0]
                    },
                }
            ),
            flush=True,
        )

    durations = []
    for _ in range(args.runs):
        receipt = rpc(
            "action:search.start.input",
            {"search": {**payload, "query": "absentfixture"}},
        )
        key = {"query_id": receipt["query_id"]}
        start = time.perf_counter()
        assert rpc("action:search.cancel.input", key)["cancelled"]
        assert rpc("query:search.results", key)["phase"] == "Cancelled"
        durations.append(elapsed(start))
    print(
        json.dumps(
            {
                "cancel_confirmed_ms": durations,
                "median_ms": statistics.median(durations),
            }
        )
    )


if __name__ == "__main__":
    main()
