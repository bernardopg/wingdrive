"""Drive both Wingdrop processes over a private address in a fresh network namespace."""

import json
import subprocess
import sys
from contextlib import ExitStack
from pathlib import Path

BIND = "10.12.0.1"
TARGET = Path("received.bin")
SOURCE = Path("offer file.bin")


def launch(stack, command, *args):
    child = subprocess.Popen(
        [sys.argv[1], "--format", "json", "network", "nearby", command, "--bind", BIND, *args],
        stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
    )
    stack.enter_context(child)
    stack.callback(child.kill)
    return child


def event(child, kind):
    line = child.stdout.readline()
    assert line, (kind, child.poll())
    fields = json.loads(line)
    assert fields[0] == kind, fields
    return fields[1:]


def finish(child, kind):
    event(child, kind)
    assert child.wait(timeout=5) == (0 if kind == "done" else 1)
    assert child.stdout.read() == ""


def receive(stack):
    return launch(stack, "receive", "--output", TARGET, "--ttl", "15")


def transfer(accept):
    with ExitStack() as stack:
        receiver = receive(stack)
        invite, ttl = event(receiver, "invite")
        assert ttl == "15"
        sender = launch(stack, "send", invite, SOURCE)
        (code,) = event(sender, "code")
        assert len(code) == 16
        size = str(SOURCE.stat().st_size)
        assert event(receiver, "offer") == [SOURCE.name, size]
        receiver.stdin.write((code if accept else "decline") + "\n")
        receiver.stdin.flush()
        for child in (sender, receiver):
            if accept:
                assert event(child, "progress") == ["0", size]
                assert event(child, "progress") == [size, size]
            finish(child, "done" if accept else "declined")
        if accept:
            assert TARGET.read_bytes() == SOURCE.read_bytes()
        else:
            assert not TARGET.exists()


SOURCE.write_bytes(bytes(range(256)) * 513)
with ExitStack() as stack:
    receiver = receive(stack)
    event(receiver, "invite")
    receiver.stdin.write("cancel\n")
    receiver.stdin.flush()
    finish(receiver, "cancelled")
    assert not TARGET.exists()
with ExitStack() as stack:
    receiver = launch(stack, "receive", "--output", TARGET, "--ttl", "1")
    event(receiver, "invite")
    finish(receiver, "expired")
    assert not TARGET.exists()
transfer(False)
transfer(True)
with ExitStack() as stack:
    TARGET.write_bytes(b"keep")
    finish(receive(stack), "exists")
    assert TARGET.read_bytes() == b"keep"
