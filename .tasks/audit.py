"""Cross-check the task files: evidence, dependencies, sprint order, links and cited paths.

Run from any folder: python3 .tasks/audit.py. It reads files only. Exit code 1 means a
broken link or an inconsistency that has no accepted explanation in AUDIT.md.
"""

import collections
import re
from pathlib import Path

TASKS = Path(__file__).resolve().parent
ROOT = TASKS.parent
AREAS = ("core", "interface", "mobile", "testing", "adapters")
CODE_PATH = re.compile(
    r"(?<![\w/.\-])((?:core|apps|packages|crates|scripts|docs|xtask|tools|\.github|packaging)"
    r"/[\w\-./]+\.(?:rs|tsx?|py|sh|ya?ml|mdx?|kt|swift|toml|json))\b"
)


def load():
    tasks = {}
    for area in AREAS:
        for path in sorted((TASKS / area).glob("*.md")):
            match = re.match(
                r"---\n(.*?)\n---\n(.*)", path.read_text("utf-8"), re.DOTALL
            )
            if not match:
                continue
            head = dict(re.findall(r"^(\w+): *(.*)$", match[1], re.MULTILINE))
            body = re.sub(r"```.*?```", "", match[2], flags=re.DOTALL)
            tasks[head["id"]] = {
                "path": path,
                "done": head["status"] == "Done",
                "status": head["status"],
                "priority": head.get("priority"),
                "sprint": int(head.get("sprint", "S99")[1:]),
                "parent": head.get("parent"),
                "deps": re.findall(r"[A-Z]+-\d+", head.get("depends_on", "")),
                "open": len(re.findall(r"^\s*[-*] \[ \]", body, re.MULTILINE)),
                "checked": len(re.findall(r"^\s*[-*] \[[xX]\]", body, re.MULTILINE)),
                "body": body,
            }
    return tasks


def broken_links(paths):
    found = []
    for path in paths:
        text = re.sub(r"```.*?```", "", path.read_text("utf-8"), flags=re.DOTALL)
        for link in re.findall(r"\]\(([^)#\s]+)", text):
            if not re.match(r"[a-z]+:", link) and not (path.parent / link).exists():
                found.append(f"{path.relative_to(ROOT)} -> {link}")
    return found


def cycles(tasks):
    state, found = {}, []

    def visit(task, trail):
        if state.get(task) == "done":
            return
        if task in trail:
            found.append(" -> ".join([*trail[trail.index(task) :], task]))
            return
        for dep in tasks[task]["deps"]:
            if dep in tasks:
                visit(dep, [*trail, task])
        state[task] = "done"

    for task in tasks:
        visit(task, [])
    return found


def main():
    tasks = load()
    opened = {i: t for i, t in tasks.items() if not t["done"]}
    waiting = [(i, d) for i, t in opened.items() for d in t["deps"] if d in opened]
    planning = [TASKS / "ROADMAP.md", TASKS / "PLANNING.md", TASKS / "AUDIT.md"]
    planning += sorted((TASKS / "sprints").glob("S*.md"))
    failures = {
        "Done with unchecked items": [
            i for i, t in tasks.items() if t["done"] and t["open"]
        ],
        "Open with every item checked": [i for i, t in opened.items() if not t["open"]],
        "Unknown dependency": [
            f"{i}: {d}" for i, t in tasks.items() for d in t["deps"] if d not in tasks
        ],
        "Dependency cycle": cycles(tasks),
        "Done with an open dependency": [
            f"{i}: {d}"
            for i, t in tasks.items()
            if t["done"]
            for d in t["deps"]
            if d in opened
        ],
        "Scheduled before its dependency": [
            f"{i}: {d}" for i, d in waiting if tasks[i]["sprint"] < tasks[d]["sprint"]
        ],
        "High waiting for a lower priority": [
            f"{i}: {d}"
            for i, d in waiting
            if tasks[i]["priority"] == "High" != tasks[d]["priority"]
        ],
        "Broken relative link": broken_links(
            [*(t["path"] for t in tasks.values()), *planning]
        ),
    }
    notes = {
        "Done without a checklist": [
            i for i, t in tasks.items() if t["done"] and not t["open"] + t["checked"]
        ],
        "Done parent with open children": sorted(
            {
                t["parent"]
                for t in opened.values()
                if t["parent"] in tasks and tasks[t["parent"]]["done"]
            }
        ),
        "Open task citing a missing path": [
            f"{i}: {p}"
            for i, t in opened.items()
            for p in sorted(set(CODE_PATH.findall(t["body"])))
            if not (ROOT / p).exists()
        ],
    }
    print(
        len(tasks),
        "tasks:",
        dict(collections.Counter(t["status"] for t in tasks.values())),
    )
    for group in (failures, notes):
        for name, items in group.items():
            print(f"\n{name}: {len(items)}")
            for item in items:
                print("  ", item)
    return int(any(failures.values()))


if __name__ == "__main__":
    raise SystemExit(main())
