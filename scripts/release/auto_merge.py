"""Merge one owner PR targeting the default branch. Never load PR code."""

import json
import os
import subprocess
import time
import urllib.error
import urllib.parse
import urllib.request
import uuid


def api(path, payload=None):
    url = f"https://api.github.com/repos/{os.environ['GITHUB_REPOSITORY']}/{path}"
    request = urllib.request.Request(
        url,
        method="GET" if payload is None else "PUT",
        data=None if payload is None else json.dumps(payload).encode(),
        headers={
            "Authorization": "Bearer " + os.environ["GH_TOKEN"],
            "Accept": "application/vnd.github+json",
            "Content-Type": "application/json",
            "X-GitHub-Api-Version": "2026-03-10",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=20) as response:
            return json.load(response)
    except urllib.error.HTTPError as exc:
        with exc:
            error = json.load(exc)
        if exc.code == 409 and payload and error.get("status") == "pending":
            return error
        raise RuntimeError(f"GitHub HTTP {exc.code}: {error.get('message')}") from exc


def checks_pass(number):
    # Use the workflow token for checks, even if the owner token only grants merge rights.
    result = subprocess.run(
        [
            "gh",
            "pr",
            "checks",
            str(number),
            "-R",
            os.environ["GITHUB_REPOSITORY"],
            "--json",
            "name,workflow,bucket",
        ],
        env={**os.environ, "GH_TOKEN": os.environ["CHECK_TOKEN"]},
        capture_output=True,
        text=True,
        check=False,
    )
    if result.returncode not in (0, 1, 8) or not result.stdout.strip():
        raise RuntimeError(result.stderr or "Could not read PR checks")
    checks = [
        item
        for item in json.loads(result.stdout)
        if (item["workflow"], item["name"]) != ("Auto-merge", "Enable auto-merge")
    ]
    return any(c["bucket"] == "pass" for c in checks) and all(
        c["bucket"] in ("pass", "skipping") for c in checks
    )


def warn_if_fallback():
    if os.environ.get("HAS_OWNER_TOKEN") == "false":
        print(
            "::warning::AUTO_MERGE_TOKEN is missing. The merge will not trigger push workflows on main."
        )


def changes_workflows(number):
    for page in range(1, 31):
        files = api(f"pulls/{number}/files?per_page=100&page={page}")
        if any(
            name.startswith(".github/workflows/")
            for file in files
            for name in (file["filename"], file.get("previous_filename", ""))
        ):
            return True
        if len(files) < 100:
            return False
    return True  # GitHub lists at most 3000 files, so the rest is unknown


def dropped_by_github(number):
    """True when GitHub itself turned auto-merge off, which it does when a push lands while it merges."""
    owner, name = os.environ["GITHUB_REPOSITORY"].split("/")
    query = """query($owner: String!, $name: String!, $number: Int!) {
      repository(owner: $owner, name: $name) {
        pullRequest(number: $number) {
          timelineItems(last: 1, itemTypes: [AUTO_MERGE_ENABLED_EVENT, AUTO_MERGE_DISABLED_EVENT]) {
            nodes { ... on AutoMergeDisabledEvent { reasonCode } }
          }
        }
      }
    }"""
    fields = ["-f", f"query={query}", "-f", f"owner={owner}", "-f", f"name={name}", "-F", f"number={number}"]
    result = subprocess.run(
        ["gh", "api", "graphql", *fields],
        env={**os.environ, "GH_TOKEN": os.environ["CHECK_TOKEN"]},
        capture_output=True,
        text=True,
        check=True,
    )
    pr = json.loads(result.stdout)["data"]["repository"]["pullRequest"]
    return any(
        node.get("reasonCode") == "not_mergeable" for node in pr["timelineItems"]["nodes"]
    )


def enable_auto_merge(number, sha, enabled_by):
    """Wingbot merges, except when the pull request changes workflows: its App may not write those."""
    wingbot = os.environ.get("WINGBOT_TOKEN")
    env = dict(os.environ)
    if wingbot and not changes_workflows(number):
        env["GH_TOKEN"] = wingbot
    else:
        warn_if_fallback()
    command = ["gh", "pr", "merge", str(number), "-R", os.environ["GITHUB_REPOSITORY"]]
    if enabled_by:
        # Only a pull request that Wingbot can no longer merge changes hands.
        if enabled_by["type"] != "Bot" or env["GH_TOKEN"] == wingbot:
            return
        subprocess.run([*command, "--disable-auto"], env=env, check=True)
    subprocess.run(
        [*command, "--auto", "--merge", "--match-head-commit", sha], env=env, check=True
    )


def merge_stack(number, sha):
    warn_if_fallback()
    path = f"pulls/{number}/merge-async"
    result = api(path, {"sha": sha, "merge_method": "merge", "bypass_rules": False})
    # Follow only the receipt for this operation, including an identical concurrent request.
    for attempt in range(21):
        status = result["status"]
        details = result["details"]
        if status in ("merged", "enqueued"):
            print(f"PR #{number}: {status}")
            return
        if status != "pending":
            raise RuntimeError(details["message"])
        if details["expected_head_sha"] != sha or details.get("bypass_rules"):
            raise RuntimeError("A different merge is pending")
        receipt = uuid.UUID(details["uuid"])
        if attempt == 20:
            raise TimeoutError(f"Merge receipt {receipt} is still pending")
        time.sleep(3)
        result = api(f"{path}/{receipt}")


def process(number, sha, continuation, pushed=False):
    repo = os.environ["GITHUB_REPOSITORY"]
    owner = repo.split("/")[0]
    pr = api(f"pulls/{number}")
    # GitHub computes mergeability asynchronously when a base or head changes.
    for delay in (1, 2, 4):
        if not pr.get("stack") or pr["mergeable_state"] != "unknown":
            break
        time.sleep(delay)
        pr = api(f"pulls/{number}")
    if (
        pr["state"] != "open"
        or pr["draft"]
        or pr["user"]["login"] != owner
        or (pr["head"]["repo"] or {}).get("full_name") != repo
        or pr["head"]["sha"] != sha
        or pr["base"]["ref"] != os.environ["DEFAULT_BRANCH"]
    ):
        return
    if not pr.get("stack"):
        if not continuation:
            enabled_by = (pr.get("auto_merge") or {}).get("enabled_by")
            # A push never turns on again what someone turned off to hold the pull request.
            if enabled_by or not pushed or dropped_by_github(number):
                enable_auto_merge(number, sha, enabled_by)
        return
    # GitHub includes every open layer below the requested PR. Only the bottom
    # layer targets the default branch. The server also enforces its ruleset.
    if pr["mergeable_state"] != "clean" or not checks_pass(number):
        print(f"PR #{number} is waiting for checks or branch protections")
        return
    merge_stack(number, sha)


def main(event):
    if "workflow_run" in event:
        run = event["workflow_run"]
        if run["event"] != "pull_request" or run["conclusion"] != "success":
            return
        repo = os.environ["GITHUB_REPOSITORY"]
        if (run["head_repository"] or {}).get("full_name") != repo:
            return
        owner = repo.split("/")[0]
        query = urllib.parse.urlencode(
            {
                "state": "open",
                "head": f"{owner}:{run['head_branch']}",
                "base": os.environ["DEFAULT_BRANCH"],
            }
        )
        for candidate in api(f"pulls?{query}"):
            if not candidate["draft"] and candidate["user"]["login"] == owner:
                process(candidate["number"], run["head_sha"], True)
    else:
        pr = event["pull_request"]
        process(
            pr["number"], pr["head"]["sha"], False, event.get("action") == "synchronize"
        )


if __name__ == "__main__":
    with open(os.environ["GITHUB_EVENT_PATH"]) as stream:
        main(json.load(stream))
