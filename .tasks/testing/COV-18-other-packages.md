---
id: COV-18
title: "Cover the other frontend packages"
status: To Do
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

The coverage report measures the other packages component and `scripts/coverage-floors.json` keeps a
floor for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run 46778484523,
2026-12-02) it reads 99.4% (6,754 / 6,796 lines). Goal: 100% of instrumented lines, with the same
rules as the rest of the epic: no exclusions to raise the average, bugs found go to
[BUGS.md](BUGS.md) with a regression test.

Scope: `packages/` except `packages/interface/` (COV-08) and `packages/ts-client/` (COV-17).

## Implementation Steps

- [ ] List the files with the most uncovered lines in the component from the latest Coverage run.
- [ ] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [ ] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [ ] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Measurement 2026-12-03

Other packages 100% (6,798 / 6,798), up from 99.4% (6,754 / 6,796). Two defects were fixed in `@wingdrive/primitives` with regression tests (BUGS.md: `PasswordInput` keyboard handler, promise toast running twice). Measured locally with `scripts/coverage-frontend.sh` and `scripts/coverage-report.py`
on `test/cov-08-17-18-frontend` (base `main` at `b30216ec1`). The criteria below wait for a Coverage
run on `main`.

## Acceptance Criteria

- [ ] The component reaches 100% of instrumented lines in a full Coverage run on `main`.
- [ ] The measured denominator does not shrink, except for files that stop being production code.
- [ ] Each defect found has a regression test that fails without its fix.
