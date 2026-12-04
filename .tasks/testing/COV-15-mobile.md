---
id: COV-15
title: "Cover the mobile app (Android and iOS)"
status: Done
assignee: bernardopg
parent: COV-00
priority: Medium
milestone: M3
sprint: S06
tags: [coverage, testing]
related_tasks: [COV-00, COV-11]
last_updated: 2026-12-04
---

## Description

The coverage report measures the mobile app component and `scripts/coverage-floors.json` keeps a
floor for it, but no COV task set a goal for it. On `main` at `a8cf40e` (Coverage run 46778484523,
2026-12-02) it reads 80.8% (5,370 / 6,649 lines). Goal: 85% of instrumented lines, with the same
rules as the rest of the epic: no exclusions to raise the average, bugs found go to
[BUGS.md](BUGS.md) with a regression test.

Scope: `apps/mobile/` TypeScript (screens, hooks, stores, the embedded core bridge).

## Implementation Steps

- [x] List the files with the most uncovered lines in the component from the latest Coverage run.
- [x] Add tests for behavior, failure paths and edge cases, in the runner that CI and the coverage
      collector already use.
- [x] Record every defect the tests find in [BUGS.md](BUGS.md), fix it and keep the test that
      reproduces it.
- [x] Raise the floor in `scripts/coverage-floors.json` to 0.5 points under the new measurement.

## Measurement 2026-12-03

Mobile 85.5% (5,696 / 6,660), up from 80.8% (5,371 / 6,649), after PR #658. PR #658 fixed three defects (BUGS.md: failed storage queries in Browse, failed jobs queries in Overview, library queries without a selected library). Measured locally with `scripts/coverage-frontend.sh` and `scripts/coverage-report.py`
on `test/cov-08-17-18-frontend` (base `main` at `b30216ec1`). The criteria below wait for a Coverage
run on `main`.

## Acceptance Criteria

- [x] The component reaches 85% of instrumented lines in a full Coverage run on `main`.
- [x] The measured denominator does not shrink, except for files that stop being production code.
- [x] Each defect found has a regression test that fails without its fix.

## Notes

The floors file had a target of 81%, which the component almost meets; 85% is the goal from
2026-12-03.

## Closed 2026-12-04

Coverage run 47199506839 on `main` at `188efa157` (2026-12-03) and the scheduled run 47280753230
at `cd0d2c77b` (2026-12-04) both read Mobile 85.5% (5,696 / 6,660). The floor in `scripts/coverage-floors.json` already
sits 0.5 points under it. The denominator moved from 6,649 to 6,660. On 2026-12-04, the four regression tests of PR #658 (`useQuery`, Browse Locations and Volumes, Overview jobs) fail with the fixes in `useQuery.ts`, `JobManagerPanel.tsx`, `LocationsGroup.tsx` and `VolumesGroup.tsx` reverted (181 pass, 4 fail; 185 pass with the fixes).
