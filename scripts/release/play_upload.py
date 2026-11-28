#!/usr/bin/env python3
"""Uploads a signed Android App Bundle to a Google Play track.

Usage:
  play_upload.py <service-account.json> <app.aab> <track> <release-notes.txt> [--package NAME]
                 [--status draft|completed] [--dry-run]

It talks to the Google Play Developer API v3 with the Python standard library and the
`openssl` command (which signs the service account's token request), so the release job
needs no extra package. One edit: insert, upload the bundle, set the track to a release
with that versionCode and the en-US notes, commit.

`--status draft` leaves the release for a person to roll out in Play Console; Play also
requires it while the app has never been published (its first release is a draft).
`--dry-run` checks the arguments and prints the plan without calling Google.

The service account must have "Release to testing tracks" (or "Release to production")
for the app in Play Console > Users and permissions. See docs/core/releases.mdx,
"Google Play".
"""

from __future__ import annotations

import base64
import json
import pathlib
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request

API = "https://androidpublisher.googleapis.com/androidpublisher/v3/applications"
UPLOAD = "https://androidpublisher.googleapis.com/upload/androidpublisher/v3/applications"
SCOPE = "https://www.googleapis.com/auth/androidpublisher"
NOTES_LIMIT = 500
TRACKS = ("internal", "alpha", "beta", "production")


def b64url(data: bytes) -> str:
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def access_token(account: dict) -> str:
    """Exchanges a JWT signed with the service account key for an OAuth access token."""
    now = int(time.time())
    header = b64url(json.dumps({"alg": "RS256", "typ": "JWT"}).encode())
    claims = b64url(
        json.dumps(
            {
                "iss": account["client_email"],
                "scope": SCOPE,
                "aud": account.get("token_uri", "https://oauth2.googleapis.com/token"),
                "iat": now,
                "exp": now + 3600,
            }
        ).encode()
    )
    signing_input = f"{header}.{claims}".encode()
    with tempfile.NamedTemporaryFile("w", suffix=".pem", delete=True) as key:
        key.write(account["private_key"])
        key.flush()
        signature = subprocess.run(
            ["openssl", "dgst", "-sha256", "-sign", key.name],
            input=signing_input,
            capture_output=True,
            check=True,
        ).stdout
    assertion = f"{header}.{claims}.{b64url(signature)}"
    body = urllib.parse.urlencode(
        {"grant_type": "urn:ietf:params:oauth:grant-type:jwt-bearer", "assertion": assertion}
    ).encode()
    request = urllib.request.Request(account.get("token_uri", "https://oauth2.googleapis.com/token"), data=body)
    with urllib.request.urlopen(request, timeout=60) as response:
        return json.load(response)["access_token"]


def call(method: str, url: str, token: str, body: dict | None = None, data: bytes | None = None) -> dict:
    headers = {"Authorization": f"Bearer {token}"}
    if body is not None:
        data = json.dumps(body).encode()
        headers["Content-Type"] = "application/json"
    elif data is not None:
        headers["Content-Type"] = "application/octet-stream"
    request = urllib.request.Request(url, data=data, method=method, headers=headers)
    try:
        with urllib.request.urlopen(request, timeout=600) as response:
            text = response.read()
            return json.loads(text) if text else {}
    except urllib.error.HTTPError as error:
        detail = error.read().decode(errors="replace")
        raise SystemExit(f"{method} {url.split('?')[0]} failed with HTTP {error.code}: {detail}") from None


def parse_args(argv: list[str]) -> dict:
    options = {"package": "com.wingdrive.app", "status": "completed", "dry_run": False}
    positional = []
    args = iter(argv)
    for arg in args:
        if arg == "--package":
            options["package"] = next(args)
        elif arg == "--status":
            options["status"] = next(args)
        elif arg == "--dry-run":
            options["dry_run"] = True
        else:
            positional.append(arg)
    if len(positional) != 4:
        raise SystemExit(__doc__)
    options["account"], options["bundle"], options["track"], options["notes"] = positional
    if options["track"] not in TRACKS:
        raise SystemExit(f"Unknown track {options['track']}; use one of {', '.join(TRACKS)}")
    if options["status"] not in ("draft", "completed"):
        raise SystemExit("--status must be draft or completed")
    return options


def main(argv: list[str]) -> int:
    options = parse_args(argv)
    bundle = pathlib.Path(options["bundle"])
    if not bundle.is_file():
        raise SystemExit(f"No bundle at {bundle}")
    notes = pathlib.Path(options["notes"]).read_text().strip()
    if len(notes) > NOTES_LIMIT:
        raise SystemExit(f"Release notes have {len(notes)} characters; Play accepts {NOTES_LIMIT}")
    package = options["package"]
    print(f"Upload {bundle.name} ({bundle.stat().st_size} bytes) to {package}, track {options['track']}, status {options['status']}")
    if options["dry_run"]:
        print(f"Release notes ({len(notes)} characters):\n{notes}")
        return 0

    account = json.loads(pathlib.Path(options["account"]).read_text())
    token = access_token(account)
    edit = call("POST", f"{API}/{package}/edits", token, body={})["id"]
    uploaded = call(
        "POST",
        f"{UPLOAD}/{package}/edits/{edit}/bundles?uploadType=media",
        token,
        data=bundle.read_bytes(),
    )
    version_code = str(uploaded["versionCode"])
    print(f"Uploaded versionCode {version_code}")
    release = {
        "versionCodes": [version_code],
        "status": options["status"],
        "releaseNotes": [{"language": "en-US", "text": notes}],
    }
    call(
        "PUT",
        f"{API}/{package}/edits/{edit}/tracks/{options['track']}",
        token,
        body={"track": options["track"], "releases": [release]},
    )
    call("POST", f"{API}/{package}/edits/{edit}:commit", token)
    print(f"Committed edit {edit}: versionCode {version_code} on {options['track']}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
