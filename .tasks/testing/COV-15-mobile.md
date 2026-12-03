---
id: COV-15
title: "Cover the mobile app (Android and iOS)"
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

The coverage report measures the mobile app component and `scripts/coverage-floors.json` keeps a
floor for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run 46778484523,
2026-12-02) it reads 80.8% (5,370 / 6,649 lines). Goal: 85% of instrumented lines, with the same
rules as the rest of the epic: no exclusions to raise the average, bugs found go to
[BUGS.md](BUGS.md) with a regression test.

Scope: `apps/mobile/` TypeScript (screens, hooks, stores, the embedded core bridge).

## Implementation Steps

- [ ] List the files with the most uncovered lines in the component from the latest Coverage run.
- [ ] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [ ] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [ ] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Measurement 2026-12-03

Mobile 85.5% (5,696 / 6,660), up from 80.8% (5,371 / 6,649), after PR #658. PR #658 fixed three defects (BUGS.md: failed storage queries in Browse, failed jobs queries in Overview, library queries without a selected library). Measured locally with `scripts/coverage-frontend.sh` and `scripts/coverage-report.py`
on `test/cov-08-17-18-frontend` (base `main` at `b30216ec1`). The criteria below wait for a Coverage
run on `main`.

## Acceptance Criteria

- [ ] The component reaches 85% of instrumented lines in a full Coverage run on `main`.
- [ ] The measured denominator does not shrink, except for files that stop being production code.
- [ ] Each defect found has a regression test that fails without its fix.

## Notes

The floors file had a target of 81%, which the component almost meets; 85% is the goal from
2026-12-03.
