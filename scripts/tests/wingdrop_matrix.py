"""Create per-route WingDrop fixtures and verify files exported by each receiver."""

import argparse
import hashlib
import itertools
import re
import secrets
from pathlib import Path

DEVICES = ("thinkpad", "homelab", "android", "iphone")


def routes():
    return itertools.permutations(DEVICES, 2)


def fixture(run, sender, receiver):
    name = f"wingdrop-{run}-{sender}-to-{receiver}.bin"
    # Cross a chunk boundary and vary every route so an old receipt cannot pass.
    return name, hashlib.shake_256(name.encode("ascii")).digest(1024 * 1024 + 17)


def prepare(root):
    root.mkdir(mode=0o700, parents=True, exist_ok=False)
    run = secrets.token_hex(8)
    (root / "run").write_text(run, encoding="ascii")
    for device in DEVICES:
        (root / "send" / device).mkdir(parents=True)
        (root / "received" / device).mkdir(parents=True)
    for sender, receiver in routes():
        name, data = fixture(run, sender, receiver)
        (root / "send" / sender / name).write_bytes(data)


def verify(root):
    run = (root / "run").read_text(encoding="ascii")
    if not re.fullmatch("[0-9a-f]{16}", run):
        raise ValueError("invalid run identifier")
    for sender, receiver in routes():
        name, data = fixture(run, sender, receiver)
        path = root / "received" / receiver / name
        expected = hashlib.sha256(data).hexdigest()
        if path.is_symlink() or not path.is_file():
            status = "missing"
        elif path.stat().st_size != len(data):
            status = "wrong size"
        else:
            with path.open("rb") as stream:
                digest = hashlib.file_digest(stream, "sha256").hexdigest()
            status = "verified" if digest == expected else "wrong digest"
        yield sender, receiver, status, expected


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("prepare", "verify"))
    parser.add_argument("directory", type=Path)
    args = parser.parse_args()
    if args.action == "prepare":
        prepare(args.directory)
        return 0

    ok = True
    for sender, receiver, status, digest in verify(args.directory):
        print(f"{sender} -> {receiver}: {status} (expected SHA-256 {digest})")
        ok &= status == "verified"
    return 0 if ok else 1


if __name__ == "__main__":
    raise SystemExit(main())
