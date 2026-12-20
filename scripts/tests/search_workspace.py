"""Replay Explorer requests, CLI search and private state on a disposable Linux daemon."""

import json
import time
from pathlib import Path

from background_search_bench import client
from interactive_replay import index, wait_for_index
from vector_search_bench import profile


def main():
    with profile(Path.cwd(), 0) as (root, _, cli, start, stop):
        (root / "sub").mkdir()
        source = root / "ledger report.txt"
        source.write_text("receipt")
        (root / "ledger old.txt").write_text("obsolete")
        (root / "invoice.txt").write_text("invoice")
        daemon = start()
        try:
            library = json.loads(cli("library", "list"))[0]
            instance = Path(library["path"]).parents[1].name
            port = 6970 + sum(instance.encode()) % 1000
            rpc, direct, background = client(port, library["id"])
            index(cli, root, "Workspace")
            wait_for_index(cli, "Workspace")
            read = "query:search.workspace"
            save = "action:search.save_workspace.input"
            state = rpc(read, None)
            assert state["history_limit"] == 0
            marker = "history-disabled-marker"
            cli("search", "files", marker)
            query = '"ledger report" AND NOT old OR invoice'
            request = {
                "query": query,
                "mode": "Normal",
                "scope": "Library",
                "filters": {"include_hidden": False},
                "pagination": {"limit": 201, "offset": 0},
                "sort": {"field": "Name", "direction": "Asc"},
            }

            def verify():
                result, _ = direct(request)
                snapshot, _ = background(request)
                assert result["total_found"] == snapshot["total_found"] == 2
                assert result["facets"] == snapshot["facets"]
                ids = [file["id"] for file in result["files"]]
                assert ids == [file["id"] for file in snapshot["files"]]
                response = json.loads(
                    cli(
                        "search",
                        "files",
                        query,
                        "--sort-field",
                        "name",
                        "--sort-direction",
                        "asc",
                        "--limit",
                        "201",
                    )
                )
                assert [file["id"] for file in response["files"]] == ids
                return ids

            ids = verify()
            receipt = rpc("action:search.start.input", {"search": request})
            token = {"query_id": receipt["query_id"]}
            cancelled = rpc("action:search.cancel.input", token)["cancelled"]
            phase = rpc("query:search.results", token)["phase"]
            assert phase == ("Cancelled" if cancelled else "Complete")
            assert verify() == ids
            state["collections"] = [{"name": "Reports", "members": ids}]
            state["saved"] = [
                {
                    "name": "Receipts",
                    "text": query,
                    "folder": False,
                    "sort_by": "name",
                    "direction": "Asc",
                    "filters": request["filters"],
                    "semantic": False,
                    "by_topic": False,
                }
            ]
            rpc(save, state)
            stop(daemon)
            daemon = start()
            restored = rpc(read, None)
            assert restored["saved"][0]["text"] == query
            assert marker not in json.dumps(restored)
            assert restored["collections"][0]["members"] == verify() == ids
            names = {f["name"]: f["id"] for f in direct(request)[0]["files"]}
            assert list(names) == ["invoice", "ledger report"]
            destination = root / "sub" / "renamed.txt"
            source.rename(destination)
            for _ in range(100):
                file = rpc("query:files.by_id", {"file_id": names["ledger report"]})
                if file and file["wing_path"]["Physical"]["path"] == str(destination):
                    break
                time.sleep(0.1)
            else:
                raise AssertionError("entry identity did not follow the move")
            restored["collections"] = []
            rpc(save, restored)
            assert not rpc(read, None)["collections"]
            assert destination.read_text() == "receipt"
            cli("library", "create", "Separate")
            other = next(
                row
                for row in json.loads(cli("library", "list"))
                if row["name"] == "Separate"
            )
            second, _, _ = client(port, other["id"])
            foreign = second(read, None)
            assert not foreign["saved"] and not foreign["collections"]
            foreign.update(history_limit=5, recent=["second-library-only"])
            second(save, foreign)
            active = rpc(read, None)
            active.update(history_limit=5, recent=["first-library-only"])
            rpc(save, active)
            active = rpc(read, None)
            active["recent"] = []
            rpc(save, active)
            assert rpc(read, None)["recent"] == []
            assert second(read, None)["recent"] == ["second-library-only"]
            print(
                "Search parity, restart, library isolation and collection move passed"
            )
        finally:
            stop(daemon)


if __name__ == "__main__":
    main()
