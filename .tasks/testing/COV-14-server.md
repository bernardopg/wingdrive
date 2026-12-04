---
id: COV-14
title: "Cover the server (`wing-server`)"
status: Done
assignee: bernardopg
parent: COV-00
priority: Medium
milestone: M3
sprint: S06
tags: [coverage, testing]
related_tasks: [COV-00, COV-11]
last_updated: 2026-12-03
---

## Description

The coverage report measures the server component and `scripts/coverage-floors.json` keeps a floor
for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run 46778484523,
2026-12-02) it reads 61.1% (250 / 409 lines). Goal: 75% of instrumented lines, with the same rules
as the rest of the epic: no exclusions to raise the average, bugs found go to [BUGS.md](BUGS.md)
with a regression test.

Scope: `apps/server/`.

## Implementation Steps

- [x] List the files with the most uncovered lines in the component from the latest Coverage run.
- [x] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [x] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [x] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Acceptance Criteria

- [x] The component reaches 75% of instrumented lines in a full Coverage run on `main`.
- [x] The measured denominator does not shrink, except for files that stop being production code.
- [x] Each defect found has a regression test that fails without its fix.

## 2026-12-03

Baseline (Coverage run 46778484523, `a8cf40e`): `apps/server/src/main.rs` is the only file, 250 / 409
lines (61.1%). The uncovered lines were `main` (argument handling, data directory and instance
resolution, daemon start, bind and serve), the `/events` SSE route, error branches of `/rpc` and of
the event bridge, the Mp4/Json/Text sidecar content types and the wildcard branch of the health
check.

What changed:

- `main` is split into `build_server` (data directory, instance paths, credentials, daemon check,
  routes), `resolve_base_data_dir`, `instance_paths` and `serve`, with no change in behavior, so
  tests can run everything except the process-level parts (logger init, `--health-check` exit,
  signal handling) in process.
- New tests in the `tests` module of `apps/server/src/main.rs` (the unit tests the collector
  already runs with `--bins`): argument parsing and rejection, instance paths and ports,
  `build_server` against a mock daemon (no daemon started; `/health` open, `/rpc` behind basic
  auth, proxied to the daemon), `serve` until its shutdown future completes, the health check on a
  wildcard address, `/events` as SSE from a mock daemon and when the daemon is unreachable, the
  event bridge stopping when its client is gone, `/rpc` with a non-UTF-8 daemon reply, the daemon
  ping when the daemon closes without a reply, a library folder without `library.json`, and the
  content type of each sidecar format. Every listener and task is local to its test and ends with
  it; no process is spawned.

Measurement: `cargo llvm-cov --no-report --locked -p wing-server --bins` (together with the shared
crates of COV-16, `WING_SKIP_WEB_BUILD=1`, `apps/web/dist` holding a stub `index.html` as the
existing `serve_web` tests need), then `cargo llvm-cov report --lcov`, filtered with
`scripts/coverage-report.py`'s rules. Before: 250 / 409 (61.1%). After: 334 / 433 (77.1%). The
denominator grew by 24 lines with the new functions. The remaining uncovered lines are `main`
itself, the production-only `DATA_DIR` branch, starting the embedded daemon, the shutdown signal
handler and the "no web bundle" response (CI builds without `apps/web/dist/index.html`, so the
full run may show that branch covered and the index branch uncovered instead).

Defects found: none in the server.

Open: the floor in `scripts/coverage-floors.json` (the coordinator raises it) and the full-run
criterion.

## Full Coverage run 2026-12-03

Coverage run 47088594187 (`main` at `2dcd3aab9`, 2026-12-03): Server goes from 61.1% (250 / 409) to 77.1% (334 / 433). The denominator grew, so no line left the
measurement. The tests found no defect in the server; the server needed a refactor of `main` into testable functions (PR #664). The floor in `scripts/coverage-floors.json` is now 0.5 points under the
measured value.

Round 3 (#669). Coverage run 47199506839 (`main` at `188efa157`, 2026-12-03): Server 91.7% (397 / 433), up from 77.1%; the floor is now 91.2.
