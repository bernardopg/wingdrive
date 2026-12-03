---
id: COV-17
title: "Cover the TypeScript client"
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

The coverage report measures the TypeScript client component and `scripts/coverage-floors.json`
keeps a floor for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run
46778484523, 2026-12-02) it reads 86.1% (1,595 / 1,853 lines). Goal: 90% of instrumented lines, with
the same rules as the rest of the epic: no exclusions to raise the average, bugs found go to
[BUGS.md](BUGS.md) with a regression test.

Scope: `packages/ts-client/` (transport, subscriptions, hooks), without the generated types.

## Implementation Steps

- [ ] List the files with the most uncovered lines in the component from the latest Coverage run.
- [ ] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [ ] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [ ] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Measurement 2026-12-03

TypeScript client 93.3% (1,727 / 1,852), up from 86.1% (1,595 / 1,853). Three defects were fixed in `useNormalizedQuery.ts` with regression tests (BUGS.md: mixed file-change batches, the string `Refresh` event, events after the sort order changes). Measured locally with `scripts/coverage-frontend.sh` and `scripts/coverage-report.py`
on `test/cov-08-17-18-frontend` (base `main` at `b30216ec1`). The criteria below wait for a Coverage
run on `main`.

## Acceptance Criteria

- [ ] The component reaches 90% of instrumented lines in a full Coverage run on `main`.
- [ ] The measured denominator does not shrink, except for files that stop being production code.
- [ ] Each defect found has a regression test that fails without its fix.
