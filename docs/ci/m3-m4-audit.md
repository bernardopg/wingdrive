# M3 and M4 acceptance audit, 2026-12-20

Baseline 40d074f3c on Linux. The board lists 33/76 done in M3 and 8/17 in
M4. The 52 remaining records include parents and their children. This audit
checks repository evidence against the first unchecked acceptance test in
each record. It does not certify external accounts, other hosts or stores.
No record meets every remaining criterion from this evidence alone.

## M3

| Records | Evidence on main | Remaining check or implementation |
| --- | --- | --- |
| DESK-099, DESK-105, DESK-106 | core/src/ops/volumes/eject, docs/ci/desktop-audit.md and core/tests/search_test.rs cover parts of drive and rule handling | Capture busy eject and reconnect, per-location history and undo of exclusions, native Linux and Windows screenshots at two scales. |
| NAV-000, NAV-001, NAV-002, NAV-003 | apps/tauri/src-tauri/src/windows.rs and apps/tauri/src/App.tsx implement native windows | Exercise monitor loss, conflict and cancellation on cross-window drops, focus routing and rename propagation. |
| SETS-000, UI-000, UI-001 | Shared controls and settings already exist under packages/interface/src | Verify two-library persistence, rollback on failed saves, keyboard focus, retries and duplicate submission. |
| TAURI-000, TAURI-004, TAURI-017, TAURI-018 | Wingbot stub tests, adminRetry.coverage.test.tsx and the Explorer smoke in ci.yml exist | Need release recovery matrix, unavailable runtime behavior, standard Windows account retry and cancellation, ten scheduled runs and effective protection evidence. |
| CORE-024, SEC-009 | CORE-024 passed the two-version checks below. ios.yml builds an unsigned app. codeql.yml lacks Swift analysis | Restore Swift analysis and verify its upload. |
| MOB-000, MOB-005, MOB-009, MOB-010 | app.json and the main Android manifest disable backup. ios.yml and release.yml build packages | Inspect the packaged manifest, compare consecutive Android upgrades on a populated library and repeat iOS simulator and provisioned launches. Publish results per channel. |
| MOB-018, MOB-019 | PairingPanel.tsx and pairingLogic.test.ts cover the invitation UI | Verify offline scanning without Google services, expiry, size by ABI and upgrade compatibility. |
| DIST-000, DIST-008, DIST-009, DIST-011, DIST-012 | packaging/flatpak and flatpak-bundle.yml build a bundle. release.yml produces platform artifacts | Validate Flathub isolation, winget install and removal, both Homebrew architectures and Snap confinement. Record one upgrade path per platform. |
| DIST-002, DIST-003, DIST-004, DIST-006 | Android builds exist. A generated package alone cannot prove delivery | Verify bilingual Play listing, internal-track idempotence, Obtainium upgrade and pinned F-Droid rebuild. |
| REL-002, DIST-001, DIST-005, DIST-010 | release.yml describes ad hoc macOS and unsigned Windows installers | Separate external gates for publisher identity, Play signer continuity, Android registration and Store certification. |
| COV-00, COV-01, COV-07, COV-08, COV-09 | COVERAGE.md, apps/cli/src/tests/coverage.rs and interface coverage tests document existing work | Reconcile missing production files, denied IPC, undo interruption, stale selections and CLI exit and JSON contracts on one revision. |
| COV-11, COV-12, COV-13 | coverage.yml already invokes the floor check. 32 tests passed with the command below | Verify archived results, per-component targets and three consecutive merged runs before closing. |

```sh
python3 -m unittest discover -s scripts/tests -p 'test_coverage*.py'
```

## M4

| Records | Evidence on main | Remaining check or implementation |
| --- | --- | --- |
| FSYNC-008, FSYNC-009 | FileSyncService.preview_sync could launch a coverage scan. sync_now replanned independently and dispatched permanent deletion before verification | Bind approval to the observed trees, stage, verify and recover. See the updated file-sync guide for changes after this baseline. |
| ACT-002 | core/tests/file_undo_test.rs exercises undo and the sync service records generations | Reconcile interrupted operations in the shared action history before declaring success. |
| FSYNC-004, FSYNC-000 | docs/core/file-sync.mdx describes a local service | Expose reviewed operations through RPC, CLI and Explorer. Compare generation, conflicts and empty repeat across surfaces. |
| FSYNC-005 | Conduits store a schedule and guard active operations in memory | Bound missed runs, restart and reconnect. Surface conflicts before unattended work. |
| FSYNC-007, NET-004 | endpoint.rs rejects remote mirror endpoints. Relay pairing tests cover identity establishment | Run independent hosts through offline lookup, route change, verified fetch and a zero-byte repeat. |
| NET-003 | core/src/ops/network/wingdrop and paired-device tests cover existing transfers | Test explicit consent, decline, expiry and retry on unpaired devices. |

Prioritize the two local safety gates before exposing writes. Keep scheduling
separate until the reviewed manual path and interruption tests pass.

## Evidence that changes the board

The ten scheduled Explorer smoke jobs through December 21 passed. In order,
the run IDs were 49023697000, 49155960943, 49408587673, 49689564425,
49839200320, 50043969528, 50283663608, 50477676073, 50615112732 and
50805110078. Runs 50043969528 and 50477676073 failed in other jobs.

On December 21 the [effective branch rules](https://api.github.com/repos/bernardopg/wingdrive/rules/branches/main)
matched the ten required check names in AGENTS.md. Explorer smoke was the
only addition to the live ruleset. The GitHub Actions integration ID is 15368.

To isolate setup failure, use an empty PLAYWRIGHT_BROWSERS_PATH and set
PLAYWRIGHT_DOWNLOAD_HOST to http://127.0.0.1:1 for the Chromium install.
Playwright 1.66.0 exited 1 with ECONNREFUSED before launching a browser.
In a separate local run, Chromium rendered a main element containing
“Explorer”. A strict assertion expecting “Missing” exited 1 with
ERR_ASSERTION. This second probe tests the failure category. For the
full Explorer regression against wing-server see TAURI-018. CI labels
setup and smoke execution separately and fails the job in either case.

The [published summary](https://github.com/bernardopg/wingdrive/blob/e10caa3a987ba9ba6c296d0de85abbdc938ef1a1/summary.json)
for merged commit 0e53362f8 on December 20 at 12:16 UTC covers core
68,544/86,643 (79.1%), desktop 6,561/7,153 (91.7%), CLI 7,049/7,423
(95.0%) and interface 29,063/43,543 (66.7%). The ratchet passed with
3,543/4,207 changed lines (84.2%). This is one merged revision, earlier
than the audit baseline. Desktop still misses 592 lines against the task's
100% goal. The configuration sets a 91.2% floor and a 95% target. Reconcile
those values explicitly before closing COV-13. No thresholds changed here.
On December 22 the owner set a 92% floor and a 95% target and dropped the
100% goal.

Eight isolated Bun suites passed 29 tests on Linux. The pairing logic and
panel contributed nine, admin retry five, undo store eleven and Wingbot
context and client four. Those fixtures do not exercise a physical pairing
session, Windows elevation or a live Wingbot service.

## Release upgrade checks, 2026-12-21

On Linux x86_64, the published 3.16.1 binaries from the Debian package
and local development binaries ran with temporary data directories and
named instances. Both report 3.16.1. The tests exercised the following
upgrade paths before the media timestamp conversion.

- Created a library with the released daemon and renamed a file from
  the CLI. Stopped it, started the development daemon against the same
  directory and verified the library ID and the outstanding rename.
  Undo restored the original name and content. The Tauri development
  app rendered Overview under Xvfb with four local volumes. The CLI
  still listed the migrated library. The desktop session had no systemd
  user bus or accessibility service.
- Paired two separate daemon processes using a generated pairing payload.
  The development peer joined a library on 3.16.1. It found a tag
  created before joining and a second created afterwards. The older
  peer found the new peer's tag with the same ID. This used one Linux
  host and separate databases.
- Created a library with 3.16.1 and indexed two local folders after
  upgrading. The released daemon could not add the temporary location
  on this host. The newer daemon indexed both folders, replaced a test
  file after plan confirmation and verified 12 bytes. After a restart,
  recovery using the generation receipt restored the previous target
  content and left the source intact.

Repeat these checks on the signed release candidates where available.
The local mirror test covers receipt recovery after completion. It does
not cover power loss during copy or a remote mirror.

### Timestamp migration, 2026-12-22

On Linux x86_64, a 3.16.1 daemon from the published Debian package
created a library and recorded a file rename. The migrated 3.17.0
development daemon opened that data directory, reported the same
library UUID, read the history and undid the rename. The file returned
to its original name with its original contents. Wait for a successful
status response before starting the test. A fixed three-second delay
was too short for one fresh library.

A second test paired the two versions on the same host, each using an
isolated directory and a named daemon. The new peer joined LegacyPeer
and found beforejoin from the initial snapshot and postjoin from the
next incremental change. The old peer found returntrip created on the
new peer. All three UUIDs matched their original values. This tests
backfill and incremental updates in both directions on Linux. Other
platforms require their own runtime checks.

### Android in-place upgrade

On a Moto G7 running LineageOS 22.2 and Android 15, the package manager
listed no Google Play Services. The original WingDrive 3.14.0 and the
local ARM64 QA build used the same signing certificate. The QA build
used ThinLTO with a single build job because full LTO exceeded the
available memory. Its version code 3160198 allows the published 3160199
build to replace it. The manifest and camera artifact checks passed.
The APK measured 52,461,351 bytes.

An in-place installation preserved the original installation date and
both test locations, WingDriveTest and WingDriveCorpus. Overview showed
9,716 indexed files. Network listed three paired devices. After granting
one-time camera access, Android reported an active rear camera client
for WingDrive. A live scan of a temporary Linux daemon's pairing QR succeeded.
The daemon recorded one encrypted peer and the phone listed four
instead of three. Removing the temporary pairing on the phone
restored the three original entries. No library was shared.
