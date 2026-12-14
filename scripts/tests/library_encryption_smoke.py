"""Run from the repository root on Linux after building wing and wing-daemon.

The probe uses disposable libraries, the local daemon protocol and Python's
standard SQLite reader. Neither the password nor any library paths leave the test.
"""

import fcntl
import json
import os
import pathlib
import pty
import secrets
import select
import signal
import socket
import sqlite3
import struct
import subprocess
import tempfile
import termios
import time

root = pathlib.Path.cwd()
name = "sec002" + secrets.token_hex(5)
port = 6970 + sum(name.encode()) % 1000
with tempfile.TemporaryDirectory(prefix="wing-sec002-") as td:
    base = pathlib.Path(td)
    env = dict(
        os.environ,
        HOME=td,
        XDG_CONFIG_HOME=td + "/config",
        XDG_DATA_HOME=td + "/data",
        XDG_CACHE_HOME=td + "/cache",
        RUST_LOG="debug",
    )
    opts = ["--data-dir", td + "/state", "--instance", name]
    pwd = secrets.token_hex(14)

    proc = None

    def start():
        global proc
        with socket.socket() as check:
            if check.connect_ex(("127.0.0.1", port)) == 0:
                raise RuntimeError("Instance port is busy")
        with (base / "daemon.log").open("ab") as log:
            proc = subprocess.Popen(
                [root / "target/debug/wing-daemon", *opts],
                env=env,
                stdout=log,
                stderr=subprocess.STDOUT,
            )
        for _ in range(300):
            assert proc.poll() is None
            with socket.socket() as c:
                if c.connect_ex(("127.0.0.1", port)) == 0:
                    break
            time.sleep(0.1)
        else:
            raise TimeoutError()

    def stop():
        if proc is not None and proc.poll() is None:
            proc.send_signal(signal.SIGINT)
            proc.wait(timeout=25)

    def rpc(method, data):
        with socket.create_connection(("127.0.0.1", port), timeout=40) as s:
            s.sendall(
                json.dumps(
                    {
                        "Action": {
                            "method": f"action:libraries.{method}.input",
                            "library_id": None,
                            "payload": data,
                        }
                    }
                ).encode()
                + b"\n"
            )
            result = json.loads(s.makefile().readline())
            assert pwd not in str(result)
            return result

    def cli(*args):
        master, slave = pty.openpty()
        fcntl.ioctl(slave, termios.TIOCSWINSZ, struct.pack("HHHH", 30, 120, 0, 0))

        child = subprocess.Popen(
            [
                "setsid",
                "--ctty",
                root / "target/debug/wing",
                *opts,
                "--format",
                "json",
                "library",
                *args,
            ],
            stdin=slave,
            stdout=slave,
            stderr=slave,
            env=dict(env, TERM="xterm-256color"),
        )
        os.close(slave)
        log = b""
        step = 0
        deadline = time.time() + 25
        while time.time() < deadline:
            if select.select([master], [], [], 0.2)[0]:
                try:
                    chunk = os.read(master, 8192)
                except OSError:
                    break
                log += chunk
                if b"\x1b[6n" in chunk:
                    os.write(master, b"\x1b[1;1R")
                if (step == 0 and b"Library password" in log) or (
                    step == 1 and b"confirm" in log.lower()
                ):
                    time.sleep(0.1)
                    os.write(master, pwd.encode() + b"\r")
                    step += 1
            elif child.poll() is not None:
                break
        os.close(master)
        if child.poll() is None:
            try:
                child.wait(timeout=2)
            except subprocess.TimeoutExpired:
                child.terminate()
                child.wait()
        assert pwd.encode() not in log
        print("cli", args[0], step, "prompts", child.returncode)
        assert child.returncode == 0

    def run(*args):
        return subprocess.check_output(
            [root / "target/debug/wing", *opts, "--format", "json", *args],
            env=env,
            timeout=45,
            text=True,
        )

    def search_vectors():
        run("library", "switch", "--library-id", lib)
        for _ in range(60):
            result = json.loads(run("search", "files", "invoice", "--mode", "semantic"))
            if any(f["name"] == "opaque" for f in result["files"]):
                print("encrypted semantic lookup ok")
                return
            time.sleep(0.25)
        raise AssertionError("missing protected search result")

    try:
        start()
        r = rpc("create", {"name": "Protected", "password": pwd})
        assert "JsonOk" in r, "create failed"
        path = pathlib.Path(r["JsonOk"]["path"])
        lib = r["JsonOk"]["library_id"]
        print("RPC create ok")
        folder = base / "sample"
        folder.mkdir()
        (folder / "opaque.txt").write_text("pagamento boleto")
        run("library", "switch", "--library-id", lib)
        run("location", "add", str(folder), "--name", "sample", "--mode", "deep")
        search_vectors()
        cli("create", "Prompt", "--password")
        stop()
        salts = set()
        for libdir in (path, path.parent / "Prompt.winglibrary"):
            for fn in ["library.db", "sync.db", "jobs.db"]:
                p = libdir / fn
                assert p.is_file(), fn
                with p.open("rb") as f:
                    header = f.read(16)
                assert (
                    header != b"SQLite format 3\0"
                    and len(header) == 16
                    and header not in salts
                )
                salts.add(header)
                try:
                    sqlite3.connect(f"file:{p}?mode=ro", uri=True).execute(
                        "select count(*) from sqlite_master"
                    ).fetchone()
                except sqlite3.DatabaseError as e:
                    assert "not a database" in str(e), str(e)
                else:
                    raise AssertionError(fn)
        print(len(salts), "distinct salts, unkeyed SQLite denied")
        start()
        for bad, expected in [
            ({}, "password required"),
            ({"password": "not-the-key"}, "Incorrect library password"),
        ]:
            before = time.monotonic()
            r = rpc("open", dict(path=str(path), **bad))
            print("denied", expected, round(time.monotonic() - before, 2))
            assert expected in str(r)
        assert (
            rpc("open", {"path": str(path), "password": pwd})["JsonOk"]["library_id"]
            == lib
        )
        print("correct password restored same UUID")
        search_vectors()
        cli("open", str(path.parent / "Prompt.winglibrary"), "--password")
        stop()
        leaks = [
            p.name
            for p in base.rglob("*")
            if p.is_file() and pwd.encode() in p.read_bytes()
        ]
        print("plaintext password matches", leaks)
        assert not leaks
    finally:
        stop()
