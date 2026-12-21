"""Exercise one-shot Wingdrop with two private LAN addresses and no daemon."""

import argparse
import hashlib
import os
import select
import shlex
import subprocess
from pathlib import Path

from two_host_fetch import Host, check


def line(proc):
    check(select.select([proc.stdout], [], [], 15)[0], "no response")
    value = proc.stdout.readline().strip()
    check(value, "unexpected EOF")
    return value


def run(peer, binary, local_ip, remote_ip):
    remote = peer.root / "wing"
    subprocess.run(
        ["scp", "-q", "-oBatchMode=yes", "--", binary, f"{peer.ssh}:{remote}"],
        check=True,
    )
    output = peer.root / "received"
    receive = [
        *peer.env,
        str(remote),
        "network",
        "nearby",
        "receive",
        "--bind",
        remote_ip,
        "--output",
        str(output),
    ]
    send = [str(binary), "network", "nearby", "send", "--bind", local_ip]
    source = Path(__file__).resolve()
    for decision in ("expire", "decline", "wrong", "collision", "accept"):
        cmd = [*receive, "--ttl", "2" if decision == "expire" else "20"]
        with subprocess.Popen(
            ["ssh", "-oBatchMode=yes", "--", peer.ssh, shlex.join(cmd)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        ) as receiver:
            invitation = line(receiver).removeprefix("Invitation: ")
            with subprocess.Popen(
                [*send, invitation, source],
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                text=True,
            ) as sender:
                code = line(sender).removeprefix("Sender code: ")
                check(len(code) == 16 and "Offered" in line(receiver), "bad offer")
                if decision == "collision":
                    peer.run("tee", output, stdin="sentinel")
                if decision == "expire":
                    receiver.wait(timeout=8)
                else:
                    receiver.stdin.write(
                        (code if decision in ("accept", "collision") else decision)
                        + "\n"
                    )
                    receiver.stdin.flush()
                _, error = receiver.communicate(timeout=25)
                _, sender_error = sender.communicate(timeout=20)
                if decision == "accept":
                    check(
                        not receiver.returncode and not sender.returncode,
                        error + sender_error,
                    )
                elif decision == "collision":
                    check(
                        receiver.returncode and sender.returncode, "unexpected success"
                    )
                    check(
                        peer.run("cat", output) == "sentinel", "overwrote existing file"
                    )
                    peer.run("rm", "--", output)
                else:
                    reason = "expired" if decision == "expire" else "declined"
                    check(
                        receiver.returncode and sender.returncode and reason in error,
                        error,
                    )
                    check(
                        peer.run("ls", "-A", peer.root).strip() == "wing",
                        "unexpected writes",
                    )
                print(decision, "ok", flush=True)
    check(
        peer.run("ls", "-A", peer.root).split() == ["received", "wing"],
        "unexpected state",
    )
    check(
        peer.run("sha256sum", output).split()[0]
        == hashlib.sha256(source.read_bytes()).hexdigest(),
        "digest mismatch",
    )
    replay = subprocess.run(
        [*send, invitation, source], check=False, timeout=15, capture_output=True
    )
    check(replay.returncode, "invitation reused")
    print("digest verified, no profile created, replay rejected")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peer")
    parser.add_argument("local_ip")
    parser.add_argument("remote_ip")
    parser.add_argument("--bin", type=Path, default=Path("target/debug/wing"))
    args = parser.parse_args()
    host = Host(args.peer)
    try:
        check(host.run("hostname").strip() != os.uname().nodename, "expected two hosts")
        run(host, args.bin.resolve(), args.local_ip, args.remote_ip)
    finally:
        host.close()
