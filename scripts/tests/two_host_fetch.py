"""Run from the Linux sender with a second Linux host reachable by SSH.

Build wing and wing-daemon first. The SSH account needs Python 3 and compatible
system libraries. Both profiles and the remote copies of the binaries are temporary.
"""

import argparse
import hashlib
import json
import shlex
import shutil
import signal
import subprocess
import time
from pathlib import Path
from uuid import uuid4


def until(probe, seconds=120):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        result = probe()
        if result:
            return result
        time.sleep(0.5)
    raise TimeoutError(probe)


def check(condition, message):
    if not condition:
        raise RuntimeError(message)


class Host:
    def __init__(self, ssh=None):
        self.ssh = ssh
        self.root = Path(self.run("mktemp", "-d", "/tmp/wing-fetch.XXXXXXXX").strip())
        check(
            self.root.parent == Path("/tmp")
            and self.root.name.startswith("wing-fetch."),
            "bad root",
        )
        self.instance = "fetch" + uuid4().hex[:16]
        self.opts = [
            "--instance",
            self.instance,
            "--data-dir",
            str(self.root / "state"),
        ]
        self.env = [
            "env",
            f"HOME={self.root}",
            f"XDG_CONFIG_HOME={self.root}/config",
            f"XDG_DATA_HOME={self.root}/data",
            f"XDG_CACHE_HOME={self.root}/cache",
        ]
        self.pid = None

    def run(self, *args, stdin=None, reject=None):
        cmd = list(map(str, args))
        if self.ssh:
            cmd = ["ssh", "-oBatchMode=yes", "--", self.ssh, shlex.join(cmd)]
        result = subprocess.run(
            cmd, check=False, input=stdin, text=True, capture_output=True, timeout=180
        )
        if reject:
            check(
                result.returncode and reject in result.stderr,
                f"expected rejection: {reject}",
            )
            return ""
        if result.returncode:
            raise RuntimeError(
                result.stderr[-400:] if stdin is None else "pairing failed"
            )
        return result.stdout

    def cli(self, *args, **kwargs):
        out = self.run(
            *self.env,
            self.root / "wing",
            *self.opts,
            "--format",
            "json",
            *args,
            **kwargs,
        )
        return json.loads(out) if out.strip() else None

    def install(self, binaries):
        for name in ("wing", "wing-daemon"):
            if self.ssh:
                subprocess.run(
                    [
                        "scp",
                        "-q",
                        "-oBatchMode=yes",
                        "--",
                        binaries / name,
                        f"{self.ssh}:{self.root}/",
                    ],
                    check=True,
                )
            else:
                shutil.copy2(binaries / name, self.root / name)

    def start(self, *, offline=False):
        port = 6970 + sum(self.instance.encode()) % 1000
        self.run(
            "python3",
            "-c",
            f"import socket; socket.socket().bind(('127.0.0.1',{port}))",
        )
        cmd = [*self.env, str(self.root / "wing-daemon"), *self.opts]
        if self.ssh:
            self.pid = int(
                self.run(
                    "sh",
                    "-c",
                    f"nohup {shlex.join(cmd)} </dev/null "
                    f">{self.root}/daemon.log 2>&1 & echo $!",
                )
            )
        else:
            with (self.root / "daemon.log").open("a") as log:
                self.process = subprocess.Popen(cmd, stdout=log, stderr=log)
                self.pid = self.process.pid

        def ready():
            try:
                return self.cli("network", "status")["running"] != offline
            except RuntimeError:
                return False

        until(ready, 45)

    def stop(self, crash=False):
        if not self.pid:
            return
        if self.ssh:
            self.run(
                "python3",
                "-c",
                """
import os, signal, sys, time
from pathlib import Path
pid = int(sys.argv[1])
cmd = Path(f'/proc/{pid}/cmdline')
def alive():
    try:
        return sys.argv[2].encode() in cmd.read_bytes().split(b'\\0')
    except FileNotFoundError:
        return False
if alive():
    os.kill(pid, signal.SIGINT)
    for _ in range(150):
        if not alive():
            break
        time.sleep(.1)
    else:
        raise TimeoutError('daemon still alive')
""",
                self.pid,
                self.root / "wing-daemon",
            )
        else:
            self.process.send_signal(signal.SIGKILL if crash else signal.SIGINT)
            self.process.wait(timeout=20)
        self.pid = None

    def close(self):
        self.stop()
        self.run("rm", "-rf", "--", self.root)


def configure_tailnet(host, peer):
    ip = peer.run("tailscale", "ip", "-4").strip()
    state = host.root / "state" / "instances" / host.instance
    config = {
        "version": 7,
        "data_dir": str(state),
        "log_level": "info",
        "telemetry_enabled": False,
        "preferences": {"theme": "system", "language": "en"},
        "services": {
            "networking_enabled": True,
            "network_transport": "tailscale",
            "tailscale_peers": [ip],
            "volume_monitoring_enabled": False,
            "fs_watcher_enabled": True,
            "auto_mount_removable": False,
        },
    }
    host.run("mkdir", "-p", state)
    host.run("tee", state / "wingdrive.json", stdin=json.dumps(config))


def private_identity(host, mode):
    status = host.cli("network", "status")
    check(not status.get("relay_url"), "unexpected public relay")
    check(
        host.cli("settings", "show")["services"]["network_transport"] == mode,
        "wrong mode",
    )
    if mode == "tailscale":
        expected = host.run("tailscale", "ip", "-4").strip() + ":47691"
        check(status["addresses"] == [expected], "unexpected Tailscale bind")
    return status["node_id"]


def replay(a, b, private=False):
    if private:
        identities = [private_identity(h, "tailscale") for h in (a, b)]
    library = a.cli("library", "create", "Proof")["library_id"]
    local = b.cli("library", "info")["id"]
    invite = a.cli("network", "pair", "generate")
    joined = b.run(
        "sh",
        "-c",
        'read -r invite; exec "$@" network pair join "$invite"',
        "join",
        *b.env,
        b.root / "wing",
        *b.opts,
        "--format",
        "json",
        stdin=invite["qr_json"] + "\n",
    )
    peer = json.loads(joined)["paired_device_id"]
    b.cli(
        "library",
        "sync-setup",
        "setup",
        "--local-library",
        local,
        "--remote-device",
        peer,
        "--remote-library",
        library,
        "--action",
        "join-remote",
        "--name",
        "Proof",
    )
    b.run(*b.env, b.root / "wing", *b.opts, "library", "switch", "--name", "Proof")
    check(b.cli("library", "info")["id"] == library, "wrong library")
    owner = next(d for d in b.cli("devices", "list") if d["is_current"])
    check(owner["id"] != peer, "expected independent devices")
    print("library", library, "sender", peer, "receiver", owner["id"], flush=True)
    source = a.root / "source"
    for side, data in (("left", b"alpha"), ("right", b"other")):
        (source / side).mkdir(parents=True)
        (source / side / "probe007.txt").write_bytes(data + b" verified bytes\n")
    a.cli("location", "add", source, "--name", "HostA", "--mode", "content")
    dest, stale, broken = (b.root / name for name in ("dest", "stale", "broken"))
    b.run("mkdir", dest, stale, broken)

    def files(host=b):
        return {
            f["wing_path"]["Physical"]["path"]: f
            for f in host.cli("search", "files", "007")["files"]
        }

    def fetch(entry, folder, *args, **kwargs):
        return b.cli("sync", "fetch", entry, folder, *args, **kwargs)

    def digest(path):
        return b.run("sha256sum", path).split()[0]

    def metadata(path):
        source_row, replica = files(a)[str(path)], files()[str(path)]
        for key in ("id", "wing_path", "size", "name", "extension", "modified_at"):
            check(source_row[key] == replica[key], f"catalog mismatch in {key}")
        return replica["id"], replica["size"], replica["modified_at"]

    def verify(path, folder, entry):
        before = metadata(path)
        plan = fetch(entry, folder)
        check(
            plan["bytes_to_copy"] == path.stat().st_size and plan["peer_online"],
            "bad plan",
        )
        receipt = fetch(entry, folder, "--apply")
        wait(receipt, "completed")
        with path.open("rb") as stream:
            expected = hashlib.file_digest(stream, "sha256").hexdigest()
        check(digest(folder / path.name) == expected, "digest mismatch")
        repeat = fetch(entry, folder, "--apply")
        check(
            repeat["already_verified"] and repeat["bytes_to_copy"] == 0,
            "nonempty repeat",
        )
        check(metadata(path) == before, "fetch changed catalog metadata")
        print(path.name, entry, path.stat().st_size, expected, "repeat 0", flush=True)

    def wait(receipt, status):
        def terminal():
            state = b.cli("job", "info", receipt["id"])["status"]
            return state if state in ("completed", "failed", "cancelled") else None

        check(until(terminal, 300) == status, f"expected {status}")

    path = source / "left/probe007.txt"
    until(lambda: len(files()) == 2)
    entry = metadata(path)[0]
    check(entry != metadata(source / "right/probe007.txt")[0], "merged duplicate names")
    a.stop()
    b.stop()
    b.start()
    check(files()[str(path)]["id"] == entry, "lost offline entry")
    check(fetch(entry, dest)["peer_online"] is False, "stale online state")
    fetch(entry, dest, "--apply", reject="Source device is offline")
    check(not b.run("ls", "-A", dest), "offline fetch wrote data")
    print("offline search retained both entries and refused the write", flush=True)
    a.start()
    until(lambda: fetch(entry, dest)["peer_online"])
    verify(path, dest, entry)
    b.run(
        "sh", "-c", 'printf "stale verified bytes\\n" > "$1"', "seed", stale / path.name
    )
    original = digest(stale / path.name)
    fetch(entry, stale, "--apply", reject="existing destination could not be verified")
    check(digest(stale / path.name) == original, "changed stale file")
    print("preserved stale destination", original, flush=True)
    path = path.rename(path.with_name("renamed007.txt"))
    until(lambda: files().get(str(path), {}).get("id") == entry)
    verify(path, dest, entry)

    renamed_entry = entry
    large = source / "interrupt007.bin"
    with large.open("wb") as stream:
        stream.truncate(256 * 1024**2)
    entry = until(lambda: files().get(str(large), {}).get("id"))
    if private:
        for host in (a, b):
            host.cli("settings", "set", "--network-transport", "local-only")
    receipt = fetch(entry, broken, "--apply")
    b.run(
        "python3",
        "-c",
        """
from pathlib import Path
import time, sys
for _ in range(3000):
    if any(p.stat().st_size > 0 for p in Path(sys.argv[1]).glob('.wing-part-*')):
        break
    time.sleep(.01)
else:
    raise TimeoutError('did not observe a partial')
""",
        broken,
    )
    a.stop(crash=True)
    wait(receipt, "failed")
    until(lambda: not b.run("ls", "-A", broken))
    print("interrupted transfer failed without publishing a file", flush=True)
    if private:
        b.stop()
        b.start()
        check(not fetch(entry, broken)["peer_online"], "removed route still online")
    a.start()
    if private:
        check(
            identities == [private_identity(h, "local-only") for h in (a, b)],
            "identity changed",
        )
        check(b.cli("library", "info")["id"] == library, "library changed")
        print("same library and endpoints after Tailscale to mDNS switch", flush=True)
    until(lambda: fetch(entry, broken)["peer_online"])
    verify(large, broken, entry)
    if private:
        verify(path, broken, renamed_entry)
        check(digest(dest / path.name) == digest(broken / path.name), "routes disagree")
        a.cli("settings", "set", "--network-transport", "tailscale")
        a.stop()
        # Simulate a missing LocalAPI client without affecting the host's VPN.
        a.env.append("PATH=/nonexistent")
        a.start(offline=True)
        status = a.cli("network", "status")
        check(
            not status["addresses"] and not status.get("relay_url"),
            "unexpected fallback",
        )
        check(
            a.cli("settings", "show")["services"]["network_transport"] == "tailscale",
            "transport reset",
        )
        print("missing Tailscale stayed offline", flush=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("peer", help="SSH host alias for the receiver")
    parser.add_argument("--bin", type=Path, default=Path("target/debug"))
    parser.add_argument(
        "--private", action="store_true", help="Start on Tailscale, retry over mDNS"
    )
    args = parser.parse_args()
    sender = Host()
    try:
        receiver = Host(args.peer)
        try:
            check(
                sender.run("hostname") != receiver.run("hostname"), "expected two hosts"
            )
            if args.private:
                configure_tailnet(sender, receiver)
                configure_tailnet(receiver, sender)
            for host in (sender, receiver):
                host.install(args.bin)
                host.start()
            replay(sender, receiver, args.private)
        finally:
            receiver.close()
    finally:
        sender.close()
