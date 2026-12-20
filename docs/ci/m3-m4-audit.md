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
| CORE-024, SEC-009 | core/Cargo.toml still uses chrono. ios.yml builds an unsigned app. codeql.yml lacks Swift analysis | Test timestamp compatibility and record the dependency decision. Restore Swift analysis and verify its upload. |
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

The last ten scheduled CI runs on main each finished the Explorer smoke job
successfully. The run IDs in chronological order are 48883928248, 49023697000,
49155960943, 49408587673, 49689564425, 49839200320, 50043969528, 50283663608,
50477676073 and 50615112732. The overall runs 50043969528 and 50477676073
failed elsewhere. The [effective branch rules](https://api.github.com/repos/bernardopg/wingdrive/rules/branches/main)
omitted Explorer smoke on December 20 even though .github/rulesets/main.json
lists it. Keep TAURI-018 open until the effective rule and remaining failure
reproduction are verified.

The [published summary](https://github.com/bernardopg/wingdrive/blob/e10caa3a987ba9ba6c296d0de85abbdc938ef1a1/summary.json)
for merged commit 0e53362f8 on December 20 at 12:16 UTC covers core
68,544/86,643 (79.1%), desktop 6,561/7,153 (91.7%), CLI 7,049/7,423
(95.0%) and interface 29,063/43,543 (66.7%). The ratchet passed with
3,543/4,207 changed lines (84.2%). This is one merged revision, earlier
than the audit baseline. Desktop still misses 592 lines against the task's
100% goal. The configuration sets a 91.2% floor and a 95% target. Reconcile
those values explicitly before closing COV-13. No thresholds changed here.

Eight isolated Bun suites passed 29 tests on Linux. The pairing logic and
panel contributed nine, admin retry five, undo store eleven and Wingbot
context and client four. Those fixtures do not exercise a physical pairing
session, Windows elevation or a live Wingbot service.
