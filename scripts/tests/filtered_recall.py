"""Exercise real search over a disposable, synthetically populated SQLite index."""

import json
import os
import sqlite3
import sys
import time
import uuid
from pathlib import Path

from vector_search_bench import profile


def seed(db, n):
    tag, tag_uuid = db.execute(
        "select id,uuid from tag where canonical_name='late'"
    ).fetchone()
    parent, volume, created = db.execute(
        "select parent_id,volume_id,created_at from entries where kind=0 limit 1"
    ).fetchone()
    db.execute("delete from entries where kind=0")
    db.execute("delete from content_identities")
    # The exhaustive oracle includes the tagged finance rows only. Tagged music
    # rows check false positives. Earlier rows have stronger lexical matches.
    for i in range(n):
        label = (
            "invoice fatura"
            if i < n - 20
            else ("payment" if i % 2 else "pagamento")
            if i < n - 10
            else "guitar violão"
        )
        identity = db.execute(
            "insert into content_identities(uuid,content_hash,kind_id,text_content,total_size,first_seen_at,last_verified_at) values(?,?,1,?,10,?,?)",
            (uuid.uuid4().bytes, str(i), label, created, created),
        ).lastrowid
        key = uuid.UUID(int=i + 1).bytes
        row = db.execute(
            "insert into entries(uuid,name,kind,extension,content_id,size,aggregate_size,child_count,file_count,created_at,modified_at,parent_id,volume_id) values(?,?,0,'txt',?,10,0,0,0,?,?,?,?)",
            (key, f"opaque-{i:06}", identity, created, created, parent, volume),
        ).lastrowid
        db.execute(
            "insert into entry_closure values(?,?,1),(?,?,0)", (parent, row, row, row)
        )
        if i >= n - 20:
            meta = db.execute(
                "insert into user_metadata(uuid,entry_uuid,custom_data,created_at,updated_at) values(?,?,'{}',?,?)",
                (uuid.uuid4().bytes, key, created, created),
            ).lastrowid
            db.execute(
                "insert into user_metadata_tag(user_metadata_id,tag_id,confidence,source,created_at,updated_at,device_uuid,uuid,version) values(?,?,1,'manual',?,?,?,?,1)",
                (meta, tag, created, created, uuid.uuid4().bytes, uuid.uuid4().bytes),
            )
    db.commit()
    oracle = {
        r[0]
        for r in db.execute(
            """select e.name from entries e join content_identities c on c.id=e.content_id join user_metadata u on u.entry_uuid=e.uuid join user_metadata_tag t on t.user_metadata_id=u.id where t.tag_id=? and c.text_content in ('payment','pagamento')""",
            (tag,),
        )
    }
    assert len(oracle) == 10
    return str(uuid.UUID(bytes=tag_uuid)), oracle


def bench(n, model):
    os.environ.pop("WINGDRIVE_SEARCH_VECTORS", None)
    with profile(Path.cwd(), 1) as (root, state, cli, start, stop):
        p = start()
        try:
            cli("location", "add", str(root), "--name", "Recall", "--mode", "deep")
            for _ in range(120):
                if (
                    json.loads(cli("location", "list"))["locations"][0]["scan_state"]
                    == "Completed"
                ):
                    break
                time.sleep(0.25)
            else:
                raise TimeoutError()
            cli("tag", "create", "late")
            db = sqlite3.connect(next(state.glob("instances/*/libraries/*/library.db")))
            db.execute("pragma foreign_keys=on")
            tag, oracle = seed(db, n)
            old = None
            for vocab in (None, model):
                if vocab:
                    stop(p)
                    os.environ["WINGDRIVE_SEARCH_VECTORS"] = vocab
                    p = start()

                def timed(q, mode, filtered=True):
                    t = time.perf_counter()
                    result = json.loads(
                        cli(
                            "search",
                            "files",
                            q,
                            "--mode",
                            mode,
                            "--limit",
                            "10",
                            *(["--tags", tag] if filtered else []),
                        )
                    )
                    return round(1000 * (time.perf_counter() - t), 2), {
                        row["name"] for row in result["files"]
                    }

                # A missing location exercises model initialization without filling any rows.
                t = time.perf_counter()
                cli(
                    "search",
                    "files",
                    "invoice",
                    "--mode",
                    "semantic",
                    "--location",
                    str(uuid.uuid4()),
                )
                startup = round(1000 * (time.perf_counter() - t), 2)
                fill, _ = timed("invoice", "semantic", False)
                version, rows = db.execute(
                    "select model,count(*) from search_vectors group by model"
                ).fetchone()
                assert rows == n, (rows, n)
                if vocab:
                    assert version != old
                old = version
                for query in ["invoice", "fatura"]:
                    for mode in ["fast", "semantic"]:
                        times = []
                        for _ in range(11):
                            ms, found = timed(query, mode)
                            times.append(ms)
                        times.sort()
                        rss = int(
                            Path(f"/proc/{p.pid}/status")
                            .read_text()
                            .split("VmHWM:")[1]
                            .split()[0]
                        )
                        print(
                            json.dumps(
                                {
                                    "n": n,
                                    "model": version,
                                    "query": query,
                                    "mode": mode,
                                    "startup_ms": startup,
                                    "fill_ms": fill,
                                    "p50": times[5],
                                    "p95": times[-1],
                                    "peak_kib": rss,
                                    "recall": len(oracle & found) / 10,
                                    "precision": len(oracle & found) / 10,
                                    "missed": sorted(oracle - found),
                                }
                            ),
                            flush=True,
                        )
            db.close()
        finally:
            stop(p)


if __name__ == "__main__":
    bench(int(sys.argv[1]), sys.argv[2])
