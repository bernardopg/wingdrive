"""Exercise the companion API in a disposable instance with no provider keys."""

import argparse
import json
import os
import socket
import subprocess
import tempfile
import time
from pathlib import Path
from urllib.error import URLError
from urllib.request import ProxyHandler, Request, build_opener


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("checkout", type=Path)
    parser.add_argument("binary", type=Path)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[2]
    checkout = args.checkout.resolve()
    if not (checkout / "packages/api-client/src/index.ts").is_file():
        parser.error("The checkout must include packages/api-client/src/index.ts")
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    api = f"http://127.0.0.1:{port}/api"
    http = build_opener(ProxyHandler({}))
    with tempfile.TemporaryDirectory(prefix="wing-live-") as home:
        config = Path(home) / "config.toml"
        config.write_text(
            f'[api]\nbind = "127.0.0.1"\nport = {port}\n'
            # Without a provider the server only exposes setup. No inference is requested.
            '[llm]\nollama_base_url = "http://127.0.0.1:1"\n'
            '[[agents]]\nid = "main"\ndefault = true\n'
        )
        env = {"HOME": home, "PATH": os.environ["PATH"], "SPACEBOT_DIR": home}
        with subprocess.Popen(
            [args.binary.resolve(), "-c", config, "start", "-f"], cwd=home, env=env
        ) as server:
            try:
                deadline = time.monotonic() + 90
                while server.poll() is None:
                    try:
                        with http.open(api + "/portal/conversations?agent_id=main", timeout=2):
                            break
                    except URLError:
                        if time.monotonic() >= deadline:
                            raise TimeoutError("Companion startup timed out") from None
                        time.sleep(0.25)
                else:
                    raise RuntimeError("Companion exited before serving requests")
                for route, field in [
                    ("portal/conversations", "agent_id"),
                    ("tasks", "owner_agent_id"),
                ]:
                    body = json.dumps(
                        {field: "main", "title": "WingDrive contract"}
                    ).encode()
                    request = Request(
                        api + "/" + route, body, {"Content-Type": "application/json"}
                    )
                    with http.open(request, timeout=10):
                        pass
                subprocess.run(
                    ["bun", "test", "apps/tauri/src/stubs/wingbot-live.test.js"],
                    cwd=root,
                    check=True,
                    timeout=30,
                    env={
                        **env,
                        "WINGBOT_LIVE": "1",
                        "WINGBOT_TEST_PORT": str(port),
                        "WINGBOT_TEST_ROOT": str(checkout),
                    },
                )
            finally:
                server.terminate()
                try:
                    server.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    server.kill()


if __name__ == "__main__":
    main()
