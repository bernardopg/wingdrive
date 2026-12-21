---
id: TAURI-018
title: "Prove reliable Explorer CI coverage"
status: To Do
assignee: bernardopg
parent: TAURI-000
priority: Medium
milestone: M3
sprint: S11
tags: [tauri, explorer, testing, ci, playwright, partial]
related_tasks: [CORE-021, TAURI-006, COV-08, COV-11]
last_updated: 2026-12-21
whitepaper: Section 6.4
---

## Outcome

Check the live branch rules against the repository ruleset. The successful rerun on #729 still reported the smoke as optional.

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [x] Record ten consecutive scheduled runs and the effective check names. Reproduce an unavailable tool download separately from a browser assertion failure.

## Engineering notes and existing criteria

## Description

The only test that drives the Explorer end to end against a real backend is
`scripts/release/explorer.cjs`. It opens a folder with 10,002 items in Chromium through an isolated
`wing-server` and checks listing, scrolling, selection and previews. It runs only in `release.yml`,
after a tag. A regression in the interface or the core that breaks the Explorer is found at release
time, when the fix costs a new tag. That is how CORE-021 showed up: the `v3.2.0` smoke saw an empty
folder, and it passed on the second try.

The desktop app and `wing-server` serve the same `packages/interface`, so this smoke covers the
Explorer of the Tauri app too. The native shell has its own unit tests (COV-07) and the bundle
smokes in `release.yml` and `windows-bundle.yml`.

## Implementation Steps

- [x] Add a job to `ci.yml` that builds the web frontend and `wing-server`, starts the server with
      its own `--data-dir` and `--instance`, and runs `scripts/release/explorer.cjs`. Run it on pull
      requests that touch `core/`, `packages/`, `apps/web/`, `apps/tauri/` or the lockfiles.
- [x] Reuse the warm `target/` cache of the Rust jobs; keep the job under 15 minutes.
- [x] Upload the screenshots, the browser console and `wing-server` log as an artifact when it fails.
- [x] Fail on any page error or failed RPC call that the smoke records, not only on a missing item.
- [x] Add a scheduled run that repeats the smoke 10 times on `main` and reports how many failed, so
      an intermittent failure such as CORE-021 is measured instead of retried away.
- [x] Keep `release.yml` running the same script on the release build.

## Acceptance Criteria

- [x] A pull request that breaks the Explorer listing fails this job (checked with a deliberate
      break on a throwaway branch: #565, 2026-11-28).
- [x] 10 scheduled runs in a row pass on `main` after CORE-021 is fixed.
- [x] The job is a required check on `main`.

## Progress

2026-11-15: the `Explorer smoke` job is in `ci.yml`. It runs whenever the change is not already
verified, builds the web interface and a debug `wing-server`, and repeats the smoke 10 times on
the nightly schedule, writing "N of 10 runs passed" to the run summary. Left: fail on failed RPC
calls (today only page errors fail the smoke), the deliberate-break check, 10 green nightly runs
and the required check.

2026-11-28: the scheduled runs of 2026-11-26 and 2026-11-27 each failed one of ten runs at the
missing location step. The cause was in the interface (CORE-025, second cause): a refetch of the
failed listing cleared the error for about 1.5 s. The smoke now forces that refetch with a
`visibilitychange` and fails if the alert goes away; against a build without the fix it failed with
"The missing location error disappeared during a refetch". RPC 5xx answers and page errors fail the
smoke; JSON-RPC errors in a 200 answer still do not, because the missing location and superseded
queries answer that way on purpose.
2026-11-28: deliberate break checked in CI. Draft #565 made `useExplorerFiles` return an empty
listing. The Explorer smoke failed (`locator.waitFor: Timeout 90000ms exceeded`, "Explorer smoke: 0
of 1 runs passed", run 46141480224), and the TypeScript unit tests failed too. #565 was closed
without merging. Left: 10 green scheduled runs, the required check, and the decision on JSON-RPC
errors in a 200 answer (see above).

2026-12-08: the smoke fails on every RPC error, not only on an HTTP error. The daemon answers a
failed query with HTTP 200 and an `Error` body; the smoke now reads each answer, records the method,
the message and the step in `rpc-errors.json`, and fails unless the error is listed in
`expectedRpcErrors` for that step. Two are listed: the deleted folder of the missing location step
(`files.directory_listing`, os error 2 or 3), and `files.media_listing` on the fixture, which is
not a location. The first local run with the new check found a real bug: the Media view of a
folder outside every location stayed on "Loading media..." and then showed nothing. It now shows
the media of the folder listing (`MediaView.tsx`, test in `explorerViews.test.tsx`), and the smoke
checks that the fixture's image is the one item of the Media view. Local run against a debug
`wing-server`: passed, no WARN or ERROR from own targets in the server log.

Scheduled runs on `main`: 9 in a row passed from 2026-11-28 to 2026-12-07 (no run on 2026-12-02).
The run of 2026-12-08 is the tenth.

Required check: `.github/rulesets/main.json` has listed `Explorer smoke` since c03ceccc2
(2026-11-23), but the live `main` ruleset does not. It was last changed on 2026-12-01, outside the
file, to add `Check server image` and `Check server image (arm64)`, and that change dropped the
smoke. The file now lists all three, so `scripts/github-settings.sh` makes the smoke required
without dropping the image checks. Run it after this pull request merges and the tenth scheduled
run passes.

## Sprint (2026-12-02)

Carried over from S05, which ended on 2026-11-25, to S06.

2026-12-20: The last ten scheduled Explorer smoke jobs passed. The effective
main rules still omit Explorer smoke. See docs/ci/m3-m4-audit.md for run IDs.

## Native readiness review on 2026-12-21

The ten scheduled jobs through run 50805110078 passed. Local download and assertion probes failed separately. The live ruleset now requires Explorer smoke from GitHub Actions and retains all nine earlier checks. See docs/ci/m3-m4-audit.md.
