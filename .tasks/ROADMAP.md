# WingDrive roadmap

Updated 2026-12-30. [How to pull work](PLANNING.md) · [White paper](../whitepaper/upstream-whitepaper.tex) · [To do](TODO.md) · [Task audit](AUDIT.md) · [Previous plan](https://github.com/bernardopg/wingdrive/blob/68d23d9be/.tasks/ROADMAP.md)

A user should be able to find a file while its disk is away, see how many
independent copies exist, reconnect the source and recover a verified copy.
The user decides when data moves. A failed or incomplete scan must never authorize deletion.

## WingDrive 3.21.0

The [3.21.0 changelog](../CHANGELOG.md#3210--2026-12-30) covers library access, interrupted jobs, disk identity, indexing, source imports and verified copies. The [December audit](AUDIT.md#december-integration-2026-12-30) lists the 20 completed tasks and the checks that remain. S08 still needs the Android transfer matrix. S10 tracks manager recovery and the release order for peer catch-up and public sharing. S11 tracks replacement disks, slow library copies and Windows checks. S19 keeps the original laptop benchmark and the classifier decision open.

## Decisions for the next release cycles

1. Finish Wingdrop between paired devices before other feature work. Since 3.18.0 both phones send and answer. The four directions between the iPhone and Linux passed on 3.19.0. Those with the Android phone still have to pass on one released version. [NET-008](core/NET-008-send-files-between-any-two-paired-devices-with-wingdrop.md) holds the plan and [NET-017](core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) the evidence that closes it.
2. Keep consent explicit. By default, each device asks until its owner trusts one paired sender in [NET-010](core/NET-010-trust-chosen-devices-to-send-without-a-prompt.md). The old global override is gone. An upgrade trusts nobody in its place and tells the user. No remote message can grant trust.
3. Show the risk of losing a last copy next. Verify [protection on a second volume](core/RED-001-verified-second-copy.md) before recommending storage tiers, and prove [SEC-011](core/SEC-011-protected-restore.md) in the same window.
4. Keep supported packages installable throughout. A broken upgrade or data-loss reproducer interrupts the queue, Wingdrop included. Publisher credentials and store review can proceed independently.
5. Expand access to guests, cloud providers and extensions only after the relevant failure and authorization tests pass.

The earlier decisions on indexing cost and the two-host path are complete: RES-002, FSYNC-007, FSYNC-008 and FSYNC-009 are Done.

## Sprint calendar

S01 through S07 retain the original decisions and evidence. S08 is the current
window. Later dates schedule backlog reviews, not delivery guarantees. Each
sprint links the first two outcomes, prerequisites, a demo and a reserve.
Completed work stays in its recorded sprint even when delivered early.

| Window | Dates | Scope | Review outcome |
|---|---|---|---|
| [S07](sprints/S07.md) | 2026-12-10 to 2026-12-23 | M5 | Find a document without blocking the desktop or hiding the limits of its index. |
| [S08](sprints/S08.md) | 2026-12-24 to 2027-01-06 | M10, M11, M3 | Send a file from a computer to each phone and back, with a clear answer. Open in the brand theme and edit it. |
| [S09](sprints/S09.md) | 2027-01-07 to 2027-01-20 | M10, M11 | Prove Wingdrop in twelve directions, with interruption, a headless server and a trusted sender. |
| [S10](sprints/S10.md) | 2027-01-21 to 2027-02-03 | M6, M7 | Distinguish a second path from a verified independent copy and restore a protected library. |
| [S11](sprints/S11.md) | 2027-02-04 to 2027-02-17 | M10, M11, M3 | Close what the Wingdrop matrix found and make shared desktop controls predictable. |
| [S12](sprints/S12.md) | 2027-02-18 to 2027-03-03 | M3 | Make a desktop update verifiable from download through first launch. |
| [S13](sprints/S13.md) | 2027-03-04 to 2027-03-17 | M3 | Make a missing or stale coverage report fail visibly. |
| [S14](sprints/S14.md) | 2027-03-18 to 2027-03-31 | M3 | Pair and rebuild the mobile apps without proprietary services or manual steps. |
| [S15](sprints/S15.md) | 2027-04-01 to 2027-04-14 | M7 | Persist the owner policy and revocation record before exposing guest reads. |
| [S16](sprints/S16.md) | 2027-04-15 to 2027-04-28 | M8 | Give each connected account an explicit set of supported actions. |
| [S17](sprints/S17.md) | 2027-04-29 to 2027-05-12 | M8 | Verify remote paths and overwrite behavior on two open storage protocols. |
| [S18](sprints/S18.md) | 2027-05-13 to 2027-05-26 | M9 | Verify derivative addressing and extension compatibility before adding automation. |
| [S19](sprints/S19.md) | 2027-05-27 to 2027-06-09 | M8 | Explain the freshness and origin of imported results. |

<!-- board:begin progress -->
## Progress

_Generated from the task front matter by the board (`just board-sync`). Do not edit by hand._

| Milestone | Phase | Done | In Progress | To Do | Progress |
|---|---|---|---|---|---|
| M0 — Inherited foundations | Done | 78 | 0 | 0 | 100% |
| M1 — Linux desktop file manager | Done | 22 | 0 | 0 | 100% |
| M2 — Linux desktop integration | Done | 75 | 0 | 0 | 100% |
| M3 — Reliable clients and distribution | Next | 75 | 0 | 48 | 61% |
| M4 — Verified file recovery and synchronization | Done | 17 | 0 | 0 | 100% |
| M5 — Bounded indexing and useful search | Done | 64 | 0 | 0 | 100% |
| M6 — Independent copies and storage policy | Next | 6 | 0 | 6 | 50% |
| M7 — Recovery, privacy and controlled sharing | Next | 4 | 0 | 29 | 12% |
| M8 — Storage providers and source imports | Later | 4 | 0 | 41 | 9% |
| M9 — Derivatives, extensions and local assistance | Later | 4 | 0 | 15 | 21% |
| M10 — Wingdrop between all paired devices | Now | 13 | 1 | 8 | 59% |
| M11 — Brand, themes and customization | Done | 15 | 0 | 0 | 100% |

| Sprint | Dates | Done | In Progress | Progress |
|---|---|---|---|---|
| [S01](sprints/S01.md) | 2026-10-01 to 2026-10-14 | 17/17 | 0 | 100% |
| [S02](sprints/S02.md) | 2026-10-15 to 2026-10-28 | 3/3 | 0 | 100% |
| [S03](sprints/S03.md) | 2026-10-07 to 2026-10-28 | 32/32 | 0 | 100% |
| [S04](sprints/S04.md) | 2026-10-29 to 2026-11-11 | 37/37 | 0 | 100% |
| [S05](sprints/S05.md) | 2026-11-12 to 2026-11-25 | 27/27 | 0 | 100% |
| [S06](sprints/S06.md) | 2026-11-26 to 2026-12-09 | 34/34 | 0 | 100% |
| [S07](sprints/S07.md) | 2026-12-10 to 2026-12-23 | 24/24 | 0 | 100% |
| **[S08](sprints/S08.md)** (current) | 2026-12-24 to 2027-01-06 | 25/31 | 1 | 81% |
| [S09](sprints/S09.md) | 2027-01-07 to 2027-01-20 | 12/18 | 0 | 67% |
| [S10](sprints/S10.md) | 2027-01-21 to 2027-02-03 | 9/23 | 0 | 39% |
| [S11](sprints/S11.md) | 2027-02-04 to 2027-02-17 | 47/69 | 0 | 68% |
| [S12](sprints/S12.md) | 2027-02-18 to 2027-03-03 | 1/9 | 0 | 11% |
| [S13](sprints/S13.md) | 2027-03-04 to 2027-03-17 | 6/11 | 0 | 55% |
| [S14](sprints/S14.md) | 2027-03-18 to 2027-03-31 | 2/13 | 0 | 15% |
| [S15](sprints/S15.md) | 2027-04-01 to 2027-04-14 | 2/22 | 0 | 9% |
| [S16](sprints/S16.md) | 2027-04-15 to 2027-04-28 | 0/13 | 0 | 0% |
| [S17](sprints/S17.md) | 2027-04-29 to 2027-05-12 | 0/10 | 0 | 0% |
| [S18](sprints/S18.md) | 2027-05-13 to 2027-05-26 | 4/19 | 0 | 21% |
| [S19](sprints/S19.md) | 2027-05-27 to 2027-06-09 | 4/22 | 0 | 18% |
<!-- board:end progress -->

## Done — M0: Inherited foundations

Keep the inherited implementation as a historical baseline. Verify any reused
capability on the current branch before depending on it.

## Done — M1: Linux desktop file manager

The installed desktop shell, CLI, navigation and core file operations established
the first usable Linux workflow. Preserve launch and operation regression tests.

## Done — M2: Linux desktop integration

Folder handling, dual panes, the tray and default file manager integration were
accepted in S03 through S05. Current removable media and coverage follow-ups
belong to M3. Historical [release notes](../CHANGELOG.md) retain version details.

## Now — M10: Wingdrop between all paired devices

The paired protocol works between Linux, Android and iPhone. Consent per device, one visible state, repair of a pairing,
resume after a restart, history, headless use and the command line are Done. The plan is [NET-008](core/NET-008-send-files-between-any-two-paired-devices-with-wingdrop.md). S08 closes the
checks on both phones and the return from the background. S09 covers the twelve directions and speed.

Exit when [NET-017](core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) records all twelve directions between a Linux desktop, a Linux server, an Android phone and an
iPhone on one published version, prompted and trusted, with matching digests and the listed failure cases. A
simulator, a local build or the reverse direction does not count. Receiving on an iPhone with the app closed is
outside this milestone.

## Next — M3: Reliable clients and distribution

Linux and Windows have signed updates. Android builds already ship. macOS and
iOS remain previews. Separate updater verification from installer signatures,
notarization, store review and real-device upgrades.

The defects that real devices showed on 3.19.0 belong here too. S11 holds them.

Exit when a fresh install, in-place upgrade and recovery preserve the same
library on each claimed platform. Require per-channel evidence, native keyboard
and scaling checks and a reproducible coverage report. Start with REL-002
and DIST-009. DESK-099 and DESK-105 are Done. Evaluate Flathub and Android signing continuity
independently of access to paid accounts.

## Done — M4: Verified file recovery and synchronization

Two Linux hosts demonstrated offline catalog lookup, reconnect, verified
receipt and a zero-byte repeat (#749). An interrupted transfer published
no partial file. The recovery tests cover changed plans, full storage and
restoration (#744, #745). Manual local mirrors and bounded scheduling
shipped separately (#745, #746). Private routing and one-time Wingdrop
invitations were verified in #750 and #752. A remote fetch transfers one
file. Mirror jobs still operate on local roots.

## Done — M5: Bounded indexing and useful search

INDEX-009, SEC-002 and SEARCH-001 through SEARCH-003 provide offline recovery,
protected databases and background and semantic search. The first semantic
request fills local vectors. Filters apply before the 5,000-candidate limit.
See docs/ci/search-workspace.md for the Explorer and CLI replay.

The final five tasks merged in #743 at d6464682c. The Explorer supports
keyword-only search, saved scopes and optional history. See the
[indexing budget](../docs/ci/indexing-budget.md) and
[vector search results](../docs/ci/vector-search.md) for measurements.

## Done — M11: Brand, themes and customization

Every client opens in WingDrive Dark. A person can create, edit, share and delete a theme with a preview of each element,
and themes travel between synced devices. CI tests the contrast of the built-in themes and refuses a documentation image
that did not go through the branding tool. Shipped in 3.18.0 ([CUSTOM-000](interface/CUSTOM-000-give-wingdrive-one-look-and-let.md)). Folder and device icons
in the colors of a custom theme on the phones follow in M3 ([MOB-028](mobile/MOB-028-color-the-folder-and-device-icons.md)).

## Next — M6: Independent copies and storage policy

The [summary query](../core/src/ops/redundancy/summary/query.rs) and at-risk
search exist. Reconcile counts before assigning a protection status. Two
paths or partitions can share one physical failure domain.

Exit when VOL-001, RED-000 and RED-001 agree on copies before and after detach,
corruption and retry. VOL-006 can then propose tier changes and explain exclusions.
An unavailable volume is neither proof of loss nor proof of a readable backup.

## Next — M7: Recovery, privacy and controlled sharing

First prove [protected library restore](core/SEC-011-protected-restore.md).
Require owner policy, grant persistence, scope and revocation before guest reads.
The initial path is read-only and private. Hosted registry publication stays optional.

Exit when wrong credentials preserve the destination, a guest cannot enumerate
siblings and revocation survives disconnect, restart and stale replay. Document
what a database backup protects separately from original file bytes.

## Later — M8: Storage providers and source imports

Use INTG-020 to expose provider capabilities and test real account boundaries.
Start with Google and existing Microsoft flows, then WebDAV and object storage.
Treat read-only source records separately from writable filesystem entries.

Exit per provider with listing, pagination, denial, retry, cursor recovery,
account isolation and a published operation matrix. ADAPT-030 and ADAPT-029
gate broader imports on visible freshness and reproducible binaries.

## Later — M9: Derivatives, extensions and local assistance

Verify sidecar addressing, cache limits and the existing WASM runtime before
expanding the SDK. Keep user content out of training by default. Require
a reviewable plan and a verified undo path for any agent mutation.

Exit when a reference extension installs, resumes and uninstalls without
changing originals, revoked handles stop working and search remains usable
without an AI model.

## White paper traceability

The [source paper](../whitepaper/upstream-whitepaper.tex) describes a design.
A row links the claim to a local artifact and the next falsifiable test.
Store packaging and coverage are delivery requirements of this project.

| Section | Evidence to start from | Remaining proof |
|---|---|---|
| 4.1 VDFS and addressing | [Addressing](../core/src/domain/addressing.rs) | VSS-001 round-trip, LOC-005 scope isolation |
| 4.2 Identity and redundancy | [Summary](../core/src/ops/redundancy/summary) | RED-001 independent verified copy |
| 4.3 Indexing | [Index verification](../core/tests/index_verify_test.rs) | INDEX-008 overlap and RES-002 resource trace |
| 4.4 Transactional actions | [Local mirror tests](../core/tests/file_sync_mirror_e2e_test.rs) | FSYNC-008 stale preview, FSYNC-009 recovery, ACT-002 durable history |
| 4.5 Library sync and networking | [Peer tests](../core/tests/sync_peer_test.rs) | NET-017 twelve directions, LSYNC-026 no lost change |
| 4.6 Local intelligence | [Word vectors](../core/src/ops/search/vectors.rs) | AI-002 licensed corpus and AI-001 reversible advice |
| 4.7 Temporal and semantic search | [Search results](../docs/ci/vector-search-results.json) | SEARCH-005 filtered recall, SRCH-004 fallback |
| 4.8–4.9 Storage tiers and classification | [Volume identity](../core/tests/volume_fingerprint_stability_test.rs) | VOL-001 intent, VOL-002 detection, VOL-006 preview |
| 4.10 Integrations | [Provider operations](../core/src/ops/integrations) | INTG-020 contract and FILE-003 interruption |
| 5 Managed peers and collaboration | [Network operations](../core/src/ops/network) | SHARE-007 revocation before SHARE-005, CLOUD-001 isolation |
| 6 Evaluation and extensions | [Tests](../core/tests), [SDK](../crates/sdk) | COV-13 comparable reports, PLUG-002 permission checks, ADAPT-030 freshness |
| 7 Security and privacy | [Protected library smoke](../scripts/tests/library_encryption_smoke.py) | SEC-011 restore and SEC-007 sharing policy |

## History

| Date | Change |
|---|---|
| 2026-12-30 | WingDrive `v3.21.0` adds per-device library roles, verified copies on another disk, disk replacement and transfer recovery. |
| 2026-12-27 | Release `v3.20.0` (#847): a copy to another device asks before it replaces a file, whole folders arrive, received files open on the iPhone, and pairing works by the words alone. All tasks reviewed: the pull orders, [TODO.md](TODO.md) and this roadmap name open work again. M11 is Done. New tasks FILE-011 to FILE-013 |
| 2026-12-26 | Release `v3.19.0`: a password for each library (#820), backup and restore of a whole library (#805), locations that survive an unplugged disk (#819) |
| 2026-12-24 | Release `v3.18.0`: WingDrive Dark and the theme editor, Wingdrop on the phones with consent for each device (#776), settings for notifications (#778), one connection state for each device (#781, #782) |
| 2026-12-24 | Brand, themes and customization become M11, with child tasks under CUSTOM-000 in S08, S09 and S11. It runs beside M10 because it needs no phone. |
| 2026-12-22 | Wingdrop becomes M10 and the first priority, in S08 and S09, with 17 child tasks under NET-008. DESK-108 and DEV-009 run beside it in M3. SEC-011 and SEC-000 move to S10 and TAURI-017 to S12. Review of all tasks against the code, CI and 3.17.0 in [AUDIT.md](AUDIT.md) |
| 2026-12-22 | Release `v3.17.0`: search in the whole library with saved queries (#739, #743, #748), one-way mirrors with recovery (#744 to #746), one-time Wingdrop (#750, #752), Homebrew tap (#772) |
| 2026-12-14 | Releases `v3.16.0` (search by similar names and text, Tailscale mode, #750) and `v3.16.1` (dependencies) |
| 2026-12-14 | SEARCH-003 merged in #729. Version 3.15.0 shipped offline recovery, protected libraries and background search. Replanned remaining capabilities by evidence and dependency. |
| 2026-12-09 | Release `v3.14.0`: cloud transfers survive outages and restarts, failed deletes fail, cloud folders show Loading (#709), OneDrive through Graph (#707), Intel macOS disk image and macOS fixes (#703), job names (#704), Media view without an index (#702), every dependency at its latest release (#698, #710) |
| 2026-12-05 | Release `v3.13.1` (#687): removable drives on Linux (#686), adapter updates, lock and restore, extra registries and author kit (#676 to #678, #680), smart copy (#681), offline-device relay (#679), fixes #682 to #685 |
| 2026-12-04 | Release `v3.13.0` (#674): defects found by coverage rounds 1 to 3 fixed (#658 to #672), JavaScript dependency advisories closed (#673) |
| 2026-12-02 | `.tasks/` audit against `main`, the releases and CI: REL-001, CORE-025, CLOUD-003 and MOB-020 Done; INTG-001 criteria restored (their 2026-11-28 edit was lost); CORE-014 Windows, TAURI-012 Windows and SETS-000 items checked; coverage measured on `main` in COV-03 to COV-06, COV-11 and COV-13; S05 leftovers moved to S06 |
| 2026-12-02 | Release `v3.12.0` (#655): Windows and Android leave beta, iOS badge in the README; the Windows retest closes TAURI-021 (#652 to #654) |
| 2026-12-01 | Releases `v3.10.0` (#637: unsigned iPhone build, devices no longer "Offline", mobile fixes) and `v3.11.0` (#639: the server image is published again) |
| 2026-11-28 | Release `v3.9.0` (#602): source search, Android background sync, Play preparation (#598), FSYNC (#599, #601), `wing` JSON (#600) |
| 2026-11-26 | Releases `v3.8.1` (#552: sync between devices) and `v3.8.2` (#556: full reconciliation of each device's data, LSYNC-024) |
| 2026-11-25 | Release `v3.8.0` (#549): adapter store (#541 to #548) |
| 2026-11-24 | Releases `v3.7.0` (#532: macOS `.dmg`, Flatpak, server archives, one `SHA256SUMS`; 3.6.0 and 3.6.1 were tagged and never published) and `v3.7.1` (#534: Settings > General loads again) |
| 2026-12-02 | Windows round of TAURI-012 on 3.11.0 in a Windows 11 virtual machine: eight fixes (#640 to #647), TAURI-019 and TAURI-020 Done, follow-ups in TAURI-021 |
| 2026-11-28 | Planning text in English: board tables, the roadmap and the open sprints S06 to S14 translated; closed sprints S03 to S05 keep their logs as written. |
| 2026-11-20 | `v3.6.0` preparation: local operations, favorites, tags and trash in the Android Explorer (MOB-007, #431), fixes in the desktop, CLI and core. COV-07 stays open. |
| 2026-11-17 | Release `v3.5.0`: Google Picker for `drive.file` accounts and one fewer Photos scope (INTG-011, INTG-003, #428), reply to Google's OAuth verification; Windows (#420, #421) and Android (#416 to #419) fixes, logs from the tray (#423), conditional Authenticode (#422). |
| 2026-11-17 | Release `v3.4.1`: Rust 1.100, Dependabot and untracked dependencies in a single PR, code scanning alerts resolved (#410), film and media kit on the site (#412), Rust CI with one feature set (#413) |
| 2026-11-16 | Release `v3.4.0`: signed updates for the AppImage and Windows (REL-001), daemon without a console on Windows (TAURI-019), `drive.file` in WingDrive's Google client (INTG-003, #407; Google verification submitted, Data Access under review), task board and MCP (DEV-007, #406), CORE-022, CORE-023, MOB-017 and Wings (BRAND-003) |
| 2026-11-15 | **M2 Done**: DESK-051 checked by the author, BRAND-003 with sidebar and phone sync on 3.3.1, CORE-021 with 15 smoke rounds, DESK-097 (window at login) fixed; DESK-000 Done. M3 becomes Now. New tasks: TAURI-018 (Explorer smoke in CI), TAURI-019 (Windows daemon in the background), CORE-022 (log noise), CORE-023 (full sync in a loop), MOB-017 (Android review). Coverage on `main`: core 53.7%, desktop 90.7%, CLI 65.9%, interface 74.5%; M3 targets met and the open COV tasks moved to M3 |
| 2026-11-15 | Release `v3.3.1` and Wings in the code (#397). Desktop app plan: S05 closes M2 with BRAND-003, DESK-051 and CORE-021 (from S06) and ships 3.4.0; S06 opens with the signed updater (REL-001), the new TAURI-018 (Explorer smoke on every pull request) and the TAURI-012 Windows round before the integrations. The Android build works with `CFLAGS=-march=native` on the host |
| 2026-11-13 | Release `v3.3.0` (#393): Google sign-in with one button through WingDrive's OAuth client built into the release (repository secrets), own-client mode, OneDrive sign-in through the browser, integration catalog, `/privacy` and `/service-terms` |
| 2026-11-13 | Integrations: "Account" and own-client modes with a card catalog (INTG-010), OneDrive sign-in through the browser (INTG-022), WingDrive's Google project and OAuth client with real sign-in working (INTG-001, INTG-004), `/privacy` and `/service-terms` on the site (INTG-002) |
| 2026-11-13 | Release `v3.2.0` (#383 to #389): Google integration with Drive and Photos in several accounts (CLOUD-004), operations and editing on cloud volumes, cloud sync, COV-07 Done with 91.6% coverage of the desktop shell and the bugs found fixed, `sdPath` to `wdPath` (BRAND-003) |
| 2026-11-13 | Every task assigned to `bernardopg`, with a milestone (M0 for those finished upstream) and a sprint; sprints S07 to S14 planned |
| 2026-11-12 | Release `v3.1.1` (#368 to #381): `FileChooser` portal (DESK-051), undo of rename and new items in Tauri (FILE-008), fixes DESK-090 to DESK-096, CORE-020, CLI-010, about 175 tests and Dependabot updates |
| 2026-11-12 | PRs #373 to #379: site with automatic deploy and Discord in English; FILE-008 Done; DESK-051 with the `FileChooser` portal backend (browsers and the package still to check); the S03/S04 revalidation found DESK-090 to DESK-096; coverage with CORE-020, CLI-010 and DESK-060 |
| 2026-11-10 | Release `v3.1.0` in preparation (#347 to #360): FILE-008 with undo in the core, CLI and web UI (the Tauri side is left); COV-03 with no data loss on a canceled copy; MOB-013 and MOB-014 Done; bundled SQLite updated (RUSTSEC-2026-0459); COV-04, COV-06 and COV-07 In Progress with 79 tests and seven bugs fixed |
| 2026-11-05 | M2: WATCH-006, DESK-016 and DESK-013 Done; review of the 2160 pt-BR strings (46 fixes); ten DESK-043 rounds with `v3.0.0` (stable, 4 of 10 under 550 MiB). DESK-043 is left to close DESK-000 |
| 2026-11-05 | Release `v3.0.0` with the first Windows installers (#331 to #334). TAURI-016 Done, Windows jobs become required checks (#336) and the README marks Windows as beta (#335). TAURI-016 leftovers spread out: checks by hand in TAURI-012, signing in REL-001, UAC in the new TAURI-017. New CLI-002 (`wing update` with no binaries in the release). M3 table with order |
| 2026-11-03 | COV-00 and COV-01 to COV-12: progressive coverage targets, core/desktop/CLI first and evidence criteria, without widening sprints already committed |
| 2026-11-02 | WingDrive independent (#310): FORK-* tasks removed from the tracker (history in git); NET-007 inherits the open criterion of FORK-007, REL-001 (S05) the signing from FORK-002, FORK-009 dropped; upstream surveys in `docs/design/history/`. S01 closed with review and retro. The package check closes 16 S04 tasks and finds DESK-039 to DESK-042; release 2.4.0 |
| 2026-10-28 | #296 merged; S02 and S03 closed with review and retro; S03 leftovers (DESK-021, DESK-023, DESK-024, WATCH-006, MOB-005, MOB-009) in S04; DESK-034 and the two DESK-029 failures (Git badge on children and status bar count) enter S04; DESK-016 gets design notes |
| 2026-10-28 | S04: DESK-029 to DESK-033 and DESK-035 with code ready (PRs #296 and #298), In Progress until the check on the Linux build; quick view of PDF, text and code (#295); pdfjs-dist 6.4 closes Dependabot alert 47 (#297); DESK-034 postponed |
| 2026-10-17 | Review of the mobile app on the Moto G7 and the emulator: epic MOB-000 with 11 tasks in `.tasks/mobile/`; MOB-001 to MOB-005 pulled into S03 |
| 2026-10-16 | `.tasks/` audit: S03 board updated, S04 and S05 planned; 65 tasks inherited from upstream parked in M4/M5; EXPL-000 and SEC-008 Done; CORE-012 and CORE-013 obsolete |
| 2026-10-15 | M2 almost closed; candidates DESK-015, DESK-016 and DESK-017 opened; mobile app translated and with typecheck in CI |
| 2026-10-07 | New M2 "Default file manager on Linux" (DESK-000) as top priority; the old M2–M4 become M3–M5 |
| 2026-10-06 | M1 complete: TAURI-006 and BRAND-002 Done; INDEX-010 integrated; multi-device sync fixed |
| 2026-10-06 | FORK-004, TAURI-014 and FORK-005 Done; Apache-2.0 license; release `v2.0.0-alpha.7` |
| 2026-10-05 | Now updated: alpha.6 published on the AUR; TAURI-013 split (TAURI-014); BRAND-002 and TAURI-006 in S02 |
| 2026-10-01 | Roadmap created; M1 defined from the review `docs/design/history/TAURI_FILEMANAGER_REVIEW_2026-09-03.md` |
