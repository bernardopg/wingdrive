#!/usr/bin/env python3
"""Merge lcov reports into per-component coverage, badges and a summary.

Usage: coverage-report.py <out-dir> <lcov.info>...

Writes to <out-dir>:
  badges/<id>.json   shields.io endpoint for the whole project, each language
                     (rust, frontend) and each component in COMPONENTS
  summary.json       the same numbers, with the commit and the time
  inventory.json     tracked source and test status by runner
  gaps.md            the largest measured gaps per component
  summary.md         a Markdown table for the workflow summary
  merged.lcov        every report merged, paths relative to the repository

A line counts as covered when any report hit it. Paths outside the repository
(dependencies), tests, benchmarks and generated code are left out. COVERAGE.md
reads the badges, so its numbers follow every run without edits.

Two corrections make the numbers describe production code:
- Rust items behind `#[cfg(test)]` (inline `mod tests` blocks, test helpers,
  `mod tests;` files) are test code, so their lines are dropped.
- Bun reports only the files a test imports. TypeScript source files of the
  frontend components that no test imports are added as uncovered, with their
  executable lines estimated from the source (`estimate_ts_lines`).
"""
import datetime
import json
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

# (id, title, path prefixes). A file belongs to the first component that matches.
COMPONENTS = [
	("core", "Core: daemon, operations, sync", ["core/"]),
	("desktop", "Desktop: Tauri shell and its crates", ["apps/tauri/"]),
	("cli", "CLI (`wing`)", ["apps/cli/"]),
	("server", "Server (`wing-server`)", ["apps/server/"]),
	("mobile", "Mobile app (Android / iOS)", ["apps/mobile/"]),
	("crates", "Shared crates", ["crates/"]),
	("interface", "Interface (React)", ["packages/interface/"]),
	("ts-client", "TypeScript client", ["packages/ts-client/"]),
	("packages", "Other packages", ["packages/"]),
]
RUST = {".rs"}
# Keep SKIP and TEST_MARKERS in sync with scripts/coverage-ratchet.py.
SKIP = (
	"/node_modules/", "/target/", "/tests/", "/benches/", "/generated/", "/dist/",
	"/__tests__/", "/__fixtures__/", "/__mocks__/", "core/benchmarks/", "core/examples/", "xtask/",
)
TEST_MARKERS = (".test.", ".spec.", ".stories.", "_test.rs")
# Frontend sources that count even when no test imports them.
FRONTEND_ROOTS = ("packages/", "apps/mobile/src/")
FRONTEND_EXT = (".ts", ".tsx")


def is_excluded(rel):
	return any(part in f"/{rel}" for part in SKIP) or any(m in rel for m in TEST_MARKERS)


def relative(path):
	p = Path(path)
	if not p.is_absolute():
		p = ROOT / p
	try:
		rel = p.resolve().relative_to(ROOT).as_posix()
	except ValueError:
		return None
	if is_excluded(rel):
		return None
	return rel


# ---- Rust: lines of items compiled only for tests ---------------------------------

TEST_CFG = re.compile(r"#\[cfg\(\s*(test|all\(\s*test\b[^\]]*)\)\s*\]")


def _rust_code_mask(text):
	"""Return a copy of `text` with comments, strings and char literals blanked.

	Newlines are kept, so offsets and line numbers stay valid, and braces inside
	literals or comments no longer count when matching blocks.
	"""
	out = list(text)
	i, n = 0, len(text)

	def blank(a, b):
		for k in range(a, min(b, n)):
			if out[k] != "\n":
				out[k] = " "

	while i < n:
		c = text[i]
		if text.startswith("//", i):
			j = text.find("\n", i)
			j = n if j < 0 else j
			blank(i, j)
			i = j
		elif text.startswith("/*", i):
			depth, j = 1, i + 2
			while j < n and depth:
				if text.startswith("/*", j):
					depth, j = depth + 1, j + 2
				elif text.startswith("*/", j):
					depth, j = depth - 1, j + 2
				else:
					j += 1
			blank(i, j)
			i = j
		elif c in "rb" and re.match(r"(?:br|r)#*\"", text[i:i + 300]) and (i == 0 or not (text[i - 1].isalnum() or text[i - 1] == "_")):
			m = re.match(r"(?:br|r)(#*)\"", text[i:])
			end = text.find('"' + m.group(1), i + m.end())
			j = n if end < 0 else end + 1 + len(m.group(1))
			blank(i, j)
			i = j
		elif c == '"':
			j = i + 1
			while j < n and text[j] != '"':
				j += 2 if text[j] == "\\" else 1
			blank(i, j + 1)
			i = j + 1
		elif c == "'":
			if i + 1 < n and text[i + 1] == "\\":
				j = text.find("'", i + 2)
				j = n if j < 0 else j
				blank(i, j + 1)
				i = j + 1
			elif i + 2 < n and text[i + 2] == "'":
				blank(i, i + 3)
				i += 3
			else:
				i += 1  # lifetime
		else:
			i += 1
	return "".join(out)


def _item_end(code, start):
	"""Offset just past the item starting at `start`: its `;` or its matching `}`."""
	i, n = start, len(code)
	while i < n and code[i] not in "{;":
		i += 1
	if i >= n or code[i] == ";":
		return min(i + 1, n)
	depth = 0
	while i < n:
		if code[i] == "{":
			depth += 1
		elif code[i] == "}":
			depth -= 1
			if depth == 0:
				return i + 1
		i += 1
	return n


def rust_test_lines(text):
	"""Line numbers of items behind `#[cfg(test)]`, and `mod name;` files they declare.

	Returns (lines, modules): `lines` holds 1-based line numbers, `modules` one
	entry per out-of-line test module (`#[cfg(test)] mod tests;`): its name, or
	its `#[path = "..."]` when it has one.
	"""
	code = _rust_code_mask(text)
	lines: set[int] = set()
	modules: list[str] = []
	for m in TEST_CFG.finditer(code):
		# Skip further attributes and whitespace to reach the item.
		i = m.end()
		path_attr = None
		while True:
			while i < len(code) and code[i].isspace():
				i += 1
			if code.startswith("#[", i):
				attr = re.match(r'#\[\s*path\s*=\s*"([^"]+)"\s*\]', text[i:])
				if attr:
					path_attr = attr.group(1)
				depth, i = 0, i + 1
				while i < len(code):
					if code[i] == "[":
						depth += 1
					elif code[i] == "]":
						depth -= 1
						if depth == 0:
							i += 1
							break
					i += 1
				continue
			break
		end = _item_end(code, i)
		decl = re.match(r"(?:pub(?:\([^)]*\))?\s+)?mod\s+(\w+)\s*;", code[i:end])
		if decl:
			modules.append(path_attr or decl.group(1))
		first = code.count("\n", 0, m.start()) + 1
		last = code.count("\n", 0, end) + 1
		lines.update(range(first, last + 1))
	return lines, modules


def rust_test_scope(rels):
	"""Map each Rust file to its test-only lines; whole test files map to None."""
	scope: dict[str, set[int] | None] = {}
	test_files: set[str] = set()
	for rel in rels:
		path = ROOT / rel
		try:
			text = path.read_text(errors="replace")
		except OSError:
			continue
		lines, modules = rust_test_lines(text)
		scope[rel] = lines
		parent = path.parent if path.name in ("mod.rs", "lib.rs", "main.rs") else path.with_suffix("")
		for name in modules:
			if name.endswith(".rs"):
				# `#[path]` is relative to the directory holding the declaring file.
				candidates = [(path.parent / name).resolve()]
			else:
				candidates = [parent / f"{name}.rs", parent / name / "mod.rs"]
			for candidate in candidates:
				try:
					test_files.add(candidate.relative_to(ROOT).as_posix())
				except ValueError:
					continue
	for rel in test_files:
		scope[rel] = None
	return scope


def drop_rust_test_code(lines):
	"""Remove test-only Rust lines (and whole test module files) from merged coverage."""
	rust = [rel for rel in lines if rel.endswith(".rs")]
	scope = rust_test_scope(rust)
	for rel in rust:
		excluded = scope.get(rel, set())
		if excluded is None:
			del lines[rel]
		elif excluded:
			lines[rel] = {n: h for n, h in lines[rel].items() if n not in excluded}
	return lines


# ---- TypeScript: files no test imports -----------------------------------------------

_CLOSING = re.compile(r"^[\s})\];,]*$")
_TYPE_DECL = re.compile(r"^\s*(?:export\s+)?(?:declare\s+)?(?:interface|type)\s+\w")


def estimate_ts_lines(text):
	"""Line numbers Bun would likely report as executable in a TypeScript file.

	Leaves out blank lines, comments, type-only imports, interface and type
	declarations, and lines holding only closing brackets. On the files Bun does
	report, this estimate is within 10% of Bun's own count for most files.
	"""
	out = []
	in_comment = False
	in_alias = False  # a `type X =` alias continued on the next lines
	type_depth = 0
	for number, line in enumerate(text.splitlines(), 1):
		s = line.strip()
		if in_comment:
			in_comment = "*/" not in s
			continue
		if type_depth:
			type_depth = max(0, type_depth + line.count("{") + line.count("(") - line.count("}") - line.count(")"))
			continue
		if in_alias:
			depth = line.count("{") + line.count("(") - line.count("}") - line.count(")")
			if depth > 0:
				type_depth = depth
			in_alias = bool(s) and not s.endswith(";")
			continue
		if not s or s.startswith("//"):
			continue
		if s.startswith("/*"):
			in_comment = "*/" not in s
			continue
		if s.startswith("import type ") or s.startswith("export type {"):
			continue
		if _TYPE_DECL.match(line):
			depth = line.count("{") + line.count("(") - line.count("}") - line.count(")")
			if depth > 0:
				type_depth = depth
			elif not s.endswith(";"):
				in_alias = True
			continue
		if _CLOSING.match(s):
			continue
		out.append(number)
	return out


def frontend_sources():
	"""Tracked TypeScript sources under FRONTEND_ROOTS, minus tests and generated code."""
	try:
		result = subprocess.run(
			["git", "ls-files", "-z", "--", *FRONTEND_ROOTS], cwd=ROOT, capture_output=True, check=True
		)
		files = [f for f in result.stdout.decode().split("\0") if f]
	except (OSError, subprocess.CalledProcessError):
		files = [p.relative_to(ROOT).as_posix() for root in FRONTEND_ROOTS for p in (ROOT / root).rglob("*")]
	return sorted(
		f for f in files
		if f.endswith(FRONTEND_EXT) and not f.endswith(".d.ts") and component_of(f) and not is_excluded(f)
	)


def add_untested_frontend(lines, has_frontend, shared_only=False):
	"""Add frontend files no test imported as uncovered. Returns the added paths."""
	if not has_frontend:
		return []
	added = []
	for rel in frontend_sources():
		if rel in lines or (shared_only and not rel.startswith("packages/")):
			continue
		try:
			numbers = estimate_ts_lines((ROOT / rel).read_text(errors="replace"))
		except OSError:
			continue
		if numbers:
			lines[rel] = {n: 0 for n in numbers}
			added.append(rel)
	return added


def integration_targets(script):
	"""Linux runs both core arrays and the explicit Cargo integration targets."""
	script = re.sub(r"#.*", "", script)
	targets = set(re.findall(r"--test ([A-Za-z0-9_-]+)", script))
	for block in re.findall(r"core_(?:contract|filesystem)_tests=\(([^)]*)\)", script):
		targets.update(block.split())
	return targets


def source_inventory(lines, estimated, tracked, tests, integration=None):
	"""Keep missing sources visible without inventing executable Rust lines."""
	rust = [p for p in tracked if p.endswith(".rs") and not is_excluded(p) and component_of(p)]
	test_modules = rust_test_scope(rust)
	rows = []
	for path in sorted(set(tracked) | set(lines)):
		if not path.endswith((".rs", ".ts", ".tsx", ".js", ".jsx")):
			continue
		component = component_of(path)
		is_rust = path.endswith(".rs")
		target = "cargo llvm-cov" if is_rust else "bun test"
		integration_test = re.fullmatch(r"(core|apps/cli)/tests/([^/]+)\.rs", path)
		if integration_test:
			target = "cargo test --test " + integration_test[2]
		elif is_rust:
			target = {"core": "wing-core", "cli": "wing-cli", "desktop": "wingdrive and desktop crates",
				"server": "wing-server"}.get(component, "cargo llvm-cov")
		elif path.startswith("packages/ts-client/tests/integration/"):
			target = "typescript_bridge_test"
		elif path.startswith("tools/board/"):
			target = "board tests"
		elif path.startswith("apps/mobile/src/"):
			target = "bun test ./src (mobile)"
		elif path in tests:
			target = f"bun test {path}"
		if integration_test and integration is not None and integration_test[2] not in integration:
			state = "test outside collector"
		elif path in estimated:
			state = "missing from Bun, estimated"
		elif is_excluded(path) or test_modules.get(path, False) is None:
			state = "excluded"
			if not is_rust and re.search(r"\.(test|spec)\.", path):
				if path not in tests and not path.startswith("apps/mobile/src/"):
					state = "test outside collector"
		elif path in lines:
			state = "covered" if any(lines[path].values()) else "zero hits"
			if not lines[path]:
				state = "no measured lines"
		elif not component:
			state = "outside components"
		elif is_rust:
			state = "absent from LLVM"
		elif path.endswith(".d.ts") or (path.startswith(FRONTEND_ROOTS) and path.endswith(FRONTEND_EXT)):
			state = "no estimated executable lines"
		else:
			state = "outside frontend discovery"
		counts = lines.get(path, {})
		covered = sum(h > 0 for h in counts.values())
		rows.append(dict(path=path, component=component, target=target, status=state,
			covered=covered, lines=len(counts), missed=len(counts) - covered))
	return rows


def write_inventory(out, lines, estimated, commit):
	tracked = subprocess.check_output(["git", "ls-files", "-z"], cwd=ROOT).decode().split("\0")
	tests = set((ROOT / "scripts/ci-frontend-tests.txt").read_text().splitlines())
	integration = integration_targets((ROOT / "scripts/ci-rust.sh").read_text())
	rows = source_inventory(lines, set(estimated), tracked, tests, integration)
	ranked = sorted(rows, key=lambda row: (-row["missed"], row["path"]))
	top = {cid: [row for row in ranked if row["component"] == cid and row["missed"]][:20]
		for cid, _, _ in COMPONENTS}
	(out / "inventory.json").write_text(json.dumps({"commit": commit, "files": rows, "top": top}, indent=2) + "\n")
	md = ["# Largest measured coverage gaps", "", f"Revision `{commit}`", ""]
	for cid, title, _ in COMPONENTS:
		md += [f"## {title}", "", "| File | Covered / measured | Missed |", "|---|---:|---:|"]
		for row in top[cid]:
			md.append(f"| `{row['path']}` | {row['covered']} / {row['lines']} | {row['missed']} |")
		md.append("")
	(out / "gaps.md").write_text("\n".join(md))


def merge(paths):
	lines: dict[str, dict[int, int]] = {}
	for path in paths:
		current = None
		for raw in Path(path).read_text(errors="replace").splitlines():
			if raw.startswith("SF:"):
				current = relative(raw[3:])
				if current:
					lines.setdefault(current, {})
			elif raw.startswith("DA:") and current:
				number, hits = raw[3:].split(",")[:2]
				counts = lines[current]
				n = int(number)
				counts[n] = max(counts.get(n, 0), int(float(hits)))
			elif raw == "end_of_record":
				current = None
	return lines


def component_of(rel):
	for cid, _, prefixes in COMPONENTS:
		if any(rel.startswith(p) for p in prefixes):
			return cid
	return None


def stats(files):
	found = sum(len(c) for c in files.values())
	hit = sum(1 for c in files.values() for h in c.values() if h > 0)
	untested = sum(1 for c in files.values() if c and not any(h > 0 for h in c.values()))
	return {
		"files": len(files), "untested_files": untested, "lines": found, "covered": hit,
		"percent": round(100 * hit / found, 1) if found else None,
	}


def color(percent):
	if percent is None:
		return "lightgrey"
	for limit, name in ((80, "brightgreen"), (60, "green"), (40, "yellowgreen"), (25, "yellow"), (10, "orange")):
		if percent >= limit:
			return name
	return "red"


def badge(label, s):
	message = f"{s['percent']:.0f}%" if s["percent"] is not None else "no tests"
	return {"schemaVersion": 1, "label": label, "message": message, "color": color(s["percent"])}


PAGE = """<!doctype html>
<html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>WingDrive coverage</title>
<style>
:root{{--bg:#14151c;--panel:#1c1d26;--line:#2a2c38;--ink:#e6e7ee;--dim:#9a9cab;--accent:#7c3aed}}
*{{box-sizing:border-box}}body{{margin:0;background:var(--bg);color:var(--ink);font:14px/1.5 system-ui,sans-serif}}
main{{max-width:1100px;margin:0 auto;padding:32px 16px}}h1{{margin:0 0 4px;font-size:24px}}
.meta{{color:var(--dim);margin-bottom:24px}}a{{color:#a78bfa}}
.cards{{display:grid;grid-template-columns:repeat(auto-fill,minmax(200px,1fr));gap:12px;margin-bottom:28px}}
.card{{background:var(--panel);border:1px solid var(--line);border-radius:10px;padding:14px}}
.card b{{display:block;font-size:22px}}.card span{{color:var(--dim);font-size:12px}}
.bar{{height:6px;background:var(--line);border-radius:3px;margin-top:8px;overflow:hidden}}
.bar i{{display:block;height:100%;background:var(--accent)}}
input{{width:100%;padding:8px 10px;margin-bottom:12px;background:var(--panel);border:1px solid var(--line);border-radius:8px;color:var(--ink)}}
table{{width:100%;border-collapse:collapse}}th,td{{text-align:left;padding:6px 8px;border-bottom:1px solid var(--line)}}
th{{color:var(--dim);font-weight:500;cursor:pointer}}td.n{{text-align:right;font-variant-numeric:tabular-nums}}
td.p{{width:160px}}code{{font-size:12px}}
</style></head><body><main>
<h1>WingDrive coverage</h1>
<div class="meta">Commit <code>{commit}</code> · {generated} · line coverage of the tests CI runs ·
<a href="https://github.com/bernardopg/wingdrive/blob/main/COVERAGE.md">how it is measured</a> · <a href="inventory.json">source inventory</a> · <a href="gaps.md">largest gaps</a></div>
<div class="cards">{cards}</div>
<input id="q" placeholder="Filter files">
<table id="t"><thead><tr><th>File</th><th>Component</th><th class="n">Covered</th><th class="n">Lines</th><th>Coverage</th></tr></thead>
<tbody>{rows}</tbody></table>
</main><script>
const q=document.getElementById('q'),rows=[...document.querySelectorAll('#t tbody tr')];
q.oninput=()=>{{const v=q.value.toLowerCase();rows.forEach(r=>r.hidden=!r.textContent.toLowerCase().includes(v))}};
document.querySelectorAll('#t th').forEach((th,i)=>th.onclick=()=>{{const b=th.parentNode.parentNode.nextElementSibling;
const s=[...b.rows].sort((a,c)=>{{const x=a.cells[i].dataset.v??a.cells[i].textContent,y=c.cells[i].dataset.v??c.cells[i].textContent;
return isNaN(x)?x.localeCompare(y):x-y}});if(th.dataset.d)s.reverse();th.dataset.d=th.dataset.d?'':'1';s.forEach(r=>b.append(r))}});
</script></body></html>
"""


def html_report(summary, per_component, files):
	from html import escape

	def pct(s):
		return f"{s['percent']:.1f}%" if s["percent"] is not None else "no tests"

	def card(title, s):
		width = s["percent"] or 0
		return (f'<div class="card"><span>{escape(title)}</span><b>{pct(s)}</b>'
			f'<span>{s["covered"]:,} / {s["lines"]:,} lines</span><div class="bar"><i style="width:{width}%"></i></div></div>')

	cards = [card("Total", summary["total"]), card("Rust", summary["rust"]), card("Frontend", summary["frontend"])]
	cards += [card(c["title"].replace("`", ""), c) for c in summary["components"] if c["lines"]]
	owner = {rel: cid for cid, members in per_component.items() for rel in members}
	rows = []
	for rel, counts in sorted(files.items(), key=lambda kv: kv[0]):
		found = len(counts)
		hit = sum(1 for h in counts.values() if h > 0)
		p = 100 * hit / found if found else 0
		rows.append(f'<tr><td><a href="https://github.com/bernardopg/wingdrive/blob/{summary["commit"] or "main"}/{escape(rel)}">'
			f'<code>{escape(rel)}</code></a></td><td>{owner.get(rel, "")}</td><td class="n">{hit}</td><td class="n">{found}</td>'
			f'<td class="p" data-v="{p:.1f}">{p:.1f}%<div class="bar"><i style="width:{p:.1f}%"></i></div></td></tr>')
	return PAGE.format(commit=escape(summary["commit"][:9] or "local"), generated=summary["generated"],
		cards="".join(cards), rows="\n".join(rows))


def load_floors(path):
	if not path:
		return {}
	data = json.loads(Path(path).read_text())
	return data.get("components", {})


def floor_status(percent, floors_cfg):
	if not floors_cfg:
		return None
	min_percent = float(floors_cfg.get("min_percent", 0))
	if percent is None:
		return "missing"
	return "ok" if percent + 1e-9 >= min_percent else "below"


def validate_components(components, floors):
	"""A truncated denominator is a collector failure, not a percentage regression."""
	if not floors:
		raise ValueError("Complete coverage requires component floors")
	by_id = {c["id"]: c for c in components}
	for cid, config in floors.items():
		entry = by_id.get(cid)
		if entry is None:
			raise ValueError(f"Missing component {cid}")
		minimum = max(1, config.get("min_lines", 0))
		if entry["lines"] < minimum:
			raise ValueError(f"Incomplete {cid}: {entry['covered']}/{entry['lines']} lines, minimum {minimum}")


def main():
	args = sys.argv[1:]
	floors_path = None
	if "--floors" in args:
		i = args.index("--floors")
		floors_path = args[i + 1]
		args = args[:i] + args[i + 2:]
	require_complete = "--require-complete" in args
	if require_complete:
		args.remove("--require-complete")
	shared_only = "--shared-only" in args
	if shared_only:
		args.remove("--shared-only")
	out, *reports = args
	out = Path(out)
	(out / "badges").mkdir(parents=True, exist_ok=True)
	lines = drop_rust_test_code(merge(reports))
	has_frontend = any(Path(rel).suffix not in RUST for rel in lines)
	if shared_only:
		lines = {path: hits for path, hits in lines.items() if path.startswith("packages/")}
	estimated = add_untested_frontend(lines, has_frontend, shared_only)
	write_inventory(out, lines, estimated, os.environ.get("GITHUB_SHA", ""))
	floors = load_floors(floors_path)

	groups = {"total": lines, "rust": {}, "frontend": {}}
	per_component = {cid: {} for cid, _, _ in COMPONENTS}
	for rel, counts in lines.items():
		groups["rust" if Path(rel).suffix in RUST else "frontend"][rel] = counts
		cid = component_of(rel)
		if cid:
			per_component[cid][rel] = counts

	components = []
	for cid, title, _ in COMPONENTS:
		s = stats(per_component[cid])
		cfg = floors.get(cid)
		status = floor_status(100 * s["covered"] / s["lines"] if s["lines"] else None, cfg)
		entry = {"id": cid, "title": title, **s}
		if cfg:
			entry["floor_percent"] = float(cfg.get("min_percent", 0))
			entry["target_percent"] = float(cfg.get("target_percent", cfg.get("min_percent", 0)))
			entry["min_lines"] = int(cfg.get("min_lines", 0))
			entry["floor_status"] = status
		components.append(entry)

	if require_complete:
		validate_components(components, floors)

	summary = {
		"commit": os.environ.get("GITHUB_SHA", ""),
		"generated": datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%MZ"),
		"total": stats(groups["total"]),
		"rust": stats(groups["rust"]),
		"frontend": stats(groups["frontend"]),
		"components": components,
	}

	writes = {"coverage": ("coverage", summary["total"]), "rust": ("rust coverage", summary["rust"]),
		"frontend-coverage": ("frontend coverage", summary["frontend"])}
	for c in summary["components"]:
		writes[f"component-{c['id']}"] = (c["id"], c)
	for name, (label, s) in writes.items():
		(out / "badges" / f"{name}.json").write_text(json.dumps(badge(label, s)) + "\n")
	(out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n")

	def row(title, s):
		pct = f"{s['percent']:.1f}%" if s["percent"] is not None else "no tests"
		floor = s.get("floor_percent")
		status = s.get("floor_status")
		floor_cell = f"{floor:.1f}%" if isinstance(floor, (int, float)) else "-"
		status_cell = status if status else "-"
		return (f"| {title} | {pct} | {floor_cell} | {status_cell} | {s['covered']:,} / {s['lines']:,}"
			f" | {s['files']} | {s['untested_files']} |")

	md = ["| Area | Lines covered | Floor | Status | Covered / measured | Files | Files without a covered line |",
		"|---|---|---|---|---|---|---|",
		row("**Total**", summary["total"]), row("Rust", summary["rust"]), row("Frontend", summary["frontend"])]
	md += [row(c["title"], c) for c in summary["components"]]
	(out / "summary.md").write_text("\n".join(md) + "\n")

	(out / "index.html").write_text(html_report(summary, per_component, groups["total"]))

	with open(out / "merged.lcov", "w") as f:
		for rel, counts in sorted(lines.items()):
			f.write(f"SF:{rel}\n")
			for n in sorted(counts):
				f.write(f"DA:{n},{counts[n]}\n")
			f.write(f"LF:{len(counts)}\nLH:{sum(1 for h in counts.values() if h > 0)}\nend_of_record\n")
	print("\n".join(md))


if __name__ == "__main__":
	main()
