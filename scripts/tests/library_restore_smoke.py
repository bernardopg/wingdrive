"""Back up a protected library and restore it on a second profile without a network.

Run from the repository root on Linux after building wing-daemon. The restore half
runs in a network namespace that has only the loopback interface, so nothing it does
can reach another machine. The password is random, lives in memory and reaches the
second half through a pipe. The script never prints it.
"""

import fcntl
import hashlib
import json
import os
import pathlib
import secrets
import shutil
import signal
import socket
import struct
import subprocess
import sys
import tempfile
import time

DAEMON = pathlib.Path.cwd() / "target/debug/wing-daemon"
CONTENT = "pagamento boleto do ficticio"


class Profile:
    """One daemon with its own home, data folder and port."""

    def __init__(self, base, name):
        self.home = base / name
        self.home.mkdir()
        self.instance = "sec011" + name + secrets.token_hex(4)
        self.port = 6970 + sum(self.instance.encode()) % 1000
        self.password = None
        env = dict(os.environ, HOME=str(self.home), RUST_LOG="debug")
        for key in ("CONFIG", "DATA", "CACHE"):
            env[f"XDG_{key}_HOME"] = str(self.home / key.lower())
        with socket.socket() as check:
            assert check.connect_ex(("127.0.0.1", self.port)), "instance port is busy"
        with (self.home / "daemon.log").open("wb") as log:
            self.process = subprocess.Popen(
                [DAEMON, "--data-dir", self.home / "state", "--instance", self.instance],
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
            )
        for _ in range(300):
            assert self.process.poll() is None, "the daemon stopped"
            with socket.socket() as probe:
                if probe.connect_ex(("127.0.0.1", self.port)) == 0:
                    return
            time.sleep(0.1)
        raise TimeoutError("the daemon did not start")

    def stop(self):
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGINT)
            self.process.wait(timeout=30)

    def call(self, method, payload, library=None):
        kind = "Query" if method.startswith("query:") else "Action"
        request = {"method": method, "library_id": library, "payload": payload}
        with socket.create_connection(("127.0.0.1", self.port), timeout=60) as link:
            link.sendall(json.dumps({kind: request}).encode() + b"\n")
            line = link.makefile().readline()
        assert self.password is None or self.password not in line, "password in a reply"
        return json.loads(line)

    def ok(self, method, payload, library=None):
        reply = self.call(method, payload, library)
        assert "JsonOk" in reply, f"{method}: {reply}"
        return reply["JsonOk"]


def digests(root):
    return {
        str(path.relative_to(root)): hashlib.sha256(path.read_bytes()).hexdigest()
        for path in sorted(root.rglob("*"))
        if path.is_file()
    }


def search(profile, library, query, mode):
    return profile.ok(
        "query:search.files",
        {
            "query": query,
            "scope": "Library",
            "mode": mode,
            "filters": {},
            "sort": {"field": "Relevance", "direction": "Desc"},
            "pagination": {"limit": 50, "offset": 0},
        },
        library,
    )["results"]


def references(profile, library):
    """What a user finds again: files, tags, locations and job history."""
    files = search(profile, library, "opaque", "Fast") + search(
        profile, library, "contract", "Fast"
    )
    tags = profile.ok("query:tags.search", {"query": "Taxes"}, library)["tags"]
    tag = tags[0]["tag"]["id"]
    tagged = profile.ok(
        "query:files.by_tag",
        {"tag_id": tag, "include_children": False, "min_confidence": 0.0},
        library,
    )
    locations = profile.ok("query:locations.list", None, library)["locations"]
    jobs = profile.ok("query:jobs.list", {"status": None}, library)["jobs"]
    pick = lambda file: [
        file["id"],
        file["name"],
        file["wing_path"],
        file["size"],
        (file.get("content_identity") or {}).get("uuid"),
        (file.get("content_identity") or {}).get("content_hash"),
    ]
    return {
        "files": sorted(pick(hit["file"]) for hit in files),
        "tags": sorted([t["tag"]["id"], t["tag"]["canonical_name"]] for t in tags),
        "tagged": sorted(json.dumps(tagged, sort_keys=True).split(",")),
        "locations": sorted([l["id"], l["name"], l["wing_path"]] for l in locations),
        "jobs": sorted([j["id"], j["name"], j["status"]] for j in jobs),
    }


def back_up(base, password):
    files = base / "files"
    files.mkdir()
    (files / "opaque.txt").write_text(CONTENT)
    (files / "contract.txt").write_text("signed in december")
    profile = Profile(base, "first")
    try:
        profile.password = password
        made = profile.ok(
            "action:libraries.create.input", {"name": "Protected", "password": password}
        )
        library = made["library_id"]
        device = profile.ok("query:core.status", None)["device_info"]["slug"]
        profile.ok(
            "action:locations.add.input",
            {
                "path": {"Physical": {"device_slug": device, "path": str(files)}},
                "name": "Papers",
                "mode": "Deep",
                "job_policies": None,
            },
            library,
        )
        for _ in range(120):
            hits = search(profile, library, "invoice", "Semantic")
            hit = [h["file"] for h in hits if h["file"]["name"] == "opaque"]
            running = profile.ok("query:jobs.list", {"status": "running"}, library)
            if hit and hit[0].get("content_identity") and not running["jobs"]:
                break
            time.sleep(0.25)
        else:
            raise AssertionError("the sample was not indexed")
        tag = profile.ok(
            "action:tags.create.input", {"canonical_name": "Taxes", "aliases": []}, library
        )["tag_id"]
        profile.ok(
            "action:tags.apply.input",
            {"targets": {"type": "EntryUuid", "ids": [hit[0]["id"]]}, "tag_ids": [tag]},
            library,
        )
        expected = references(profile, library)
        assert expected["files"] and expected["tags"] and expected["jobs"]
        backup = base / "backup"
        profile.ok(
            "action:libraries.export.input",
            {
                "library_id": library,
                "export_path": str(backup),
                "include_thumbnails": False,
                "include_previews": False,
            },
            library,
        )
    finally:
        profile.stop()
    manifest = json.loads((backup / "backup.json").read_text())
    assert manifest["protected"] and manifest["library_id"] == library
    for item in manifest["files"]:
        data = (backup / item["path"]).read_bytes()
        assert len(data) == item["size"]
        assert not item["path"].endswith(".db") or data[:16] != b"SQLite format 3\0"
        assert CONTENT.encode() not in data
    print("backup of an open library:", ", ".join(f["path"] for f in manifest["files"]))
    return {"library": library, "source": made["path"], "expected": expected}


def go_offline():
    """Brings loopback up and proves that there is no other way out."""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as control:
        request = struct.pack("16sH14x", b"lo", 0x1 | 0x40)
        fcntl.ioctl(control, 0x8914, request)
    links = [line.split(":")[0].strip() for line in open("/proc/net/dev") if ":" in line]
    assert links == ["lo"], links
    with socket.socket() as probe:
        probe.settimeout(3)
        error = probe.connect_ex(("1.1.1.1", 443))
    assert error, "the network is still reachable"
    print("offline: only", links[0], "exists, outside connect fails:", os.strerror(error))


def restore(base, state, password):
    go_offline()
    backup = base / "backup"
    watched = {
        "source": pathlib.Path(state["source"]),
        "backup": backup,
        "originals": base / "files",
    }
    before = {name: digests(path) for name, path in watched.items()}
    profile = Profile(base, "second")
    try:
        profile.password = password
        other = profile.ok("action:libraries.create.input", {"name": "Protected"})
        other_path = pathlib.Path(other["path"])
        profile.ok(
            "action:libraries.delete.input",
            {"library_id": other["library_id"], "delete_data": False},
            other["library_id"],
        )
        watched["existing libraries"] = other_path.parent
        before["existing libraries"] = digests(other_path.parent)

        def refuse(case, folder, reason, **secret):
            reply = profile.call(
                "action:libraries.restore.input", {"backup_path": str(folder), **secret}
            )
            assert "JsonOk" not in reply and reason in str(reply), f"{case}: {reply}"
            for name, path in watched.items():
                assert digests(path) == before[name], f"{case} changed the {name}"
            print("refused, nothing changed:", case)

        refuse("missing password", backup, "password required")
        refuse("wrong password", backup, "Incorrect library password", password="wrong")
        for name in ("library.db", "jobs.db", "library.json", "backup.json"):
            damaged = base / "damaged"
            shutil.copytree(backup, damaged)
            with (damaged / name).open("r+b") as file:
                file.truncate((damaged / name).stat().st_size // 2)
            refuse(f"truncated {name}", damaged, "Backup error", password=password)
            shutil.rmtree(damaged)

        done = profile.ok(
            "action:libraries.restore.input",
            {"backup_path": str(backup), "password": password},
        )
        assert done["library_id"] == state["library"]
        assert done["path"] != str(other_path)
        found = references(profile, state["library"])
        for name, expected in state["expected"].items():
            assert found[name] == expected, f"{name}: {found[name]} != {expected}"
            print(f"equal after the restore: {name} ({len(expected)})")
        for name in ("source", "backup", "originals"):
            assert digests(watched[name]) == before[name], f"the restore changed the {name}"
        assert not [p for p in other_path.parent.iterdir() if p.name.startswith(".wing-")]
        kept = digests(other_path)
        assert kept == {
            path.split("/", 1)[1]: digest
            for path, digest in before["existing libraries"].items()
            if path.startswith(other_path.name + "/")
        }
    finally:
        profile.stop()


def main():
    if sys.argv[1:] == ["--offline"]:
        given = json.load(sys.stdin)
        return restore(pathlib.Path(given["base"]), given["state"], given["password"])
    password = secrets.token_hex(14)
    with tempfile.TemporaryDirectory(prefix="wing-sec011-") as folder:
        base = pathlib.Path(folder)
        state = back_up(base, password)
        given = {"base": folder, "state": state, "password": password}
        offline = subprocess.run(
            ["unshare", "--map-root-user", "--net", sys.executable, __file__, "--offline"],
            input=json.dumps(given),
            text=True,
        )
        assert offline.returncode == 0, "the offline half failed"
        leaks = [
            path.name
            for path in base.rglob("*")
            if path.is_file() and password.encode() in path.read_bytes()
        ]
        assert not leaks, leaks
        print("password in files or logs:", leaks)


if __name__ == "__main__":
    main()
