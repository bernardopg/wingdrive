---
id: SEC-011
assignee: bernardopg
parent: SEC-000
tags: [vdfs, sec]
title: "Restore a protected library on a clean profile"
status: Done
milestone: M7
sprint: S10
priority: High
last_updated: 2026-12-27
whitepaper: Section 7.1
depends_on: [SEC-002]
---

## Outcome

Use a disposable password-protected library with tags, search vectors and job history. Inventory what the supported backup actually includes.

Prerequisites: [SEC-002](../core/SEC-002-database-encryption.md).

Start with [scripts/tests/library_encryption_smoke.py](../../scripts/tests/library_encryption_smoke.py), [core/src/ops/libraries](../../core/src/ops/libraries).

## Acceptance test

- [x] Restore offline to a second profile. Compare UUIDs, tags and file references. Wrong or missing credentials and truncated backups must preserve the source and any existing destination.

## Delivery steps

1. Use throwaway secrets and two isolated profiles. Take a consistent supported backup and record its manifest.
2. Restore to an empty destination with networking disabled. Check protected databases, source availability and rebuildable derivatives separately.
3. Repeat with invalid inputs. Document recovery boundaries, including whether original file bytes need a separate backup.

## Planning review, 2026-12-22

Moved from S08 to S10 because Wingdrop (M10) takes S08 and S09. Priority and scope are unchanged. No restore was attempted.

## Evidence (2026-12-26)

Merged in #805 at 36ee124b0. Checked at 0a9fb2bbb on Linux (Ubuntu 24.04) with disposable passwords and two isolated profiles.

Before the change, `libraries.export` reported success but wrote only `library.json` and a `database.sql` that held a comment. No operation restored a library. `libraries.export` now copies each database with `VACUUM INTO` and records the size and BLAKE3 digest of each file in `backup.json`. `libraries.restore` and `wing library restore` check the backup in a hidden folder and rename it into place.

| Check | Command | Observed |
|---|---|---|
| Restore offline to a second profile | `python3 scripts/tests/library_restore_smoke.py` (second daemon under `unshare --net`) | Restored. Only `lo` existed |
| Same UUIDs, tags and file references | the same script, and `cargo test -p wing-core --test library_restore_test -- --test-threads=1` | Library, file, content, tag, location and job references are equal, and all columns of 11 index tables, search vectors included |
| Wrong or missing password | the same | Refused. Source, backup and existing libraries are equal byte by byte |
| Truncated or changed backup | the same | Refused. Nothing changed |
| Existing destination | the same | The same library ID is refused. The same name gets a new folder |
| Password in output or logs | the smoke script | No match |

Four tests fail on the old code. The `wing-core` library tests (1250) and the CLI tests (796) passed.

A backup holds the index, tags, locations, search vectors, jobs, sync log and source databases, encrypted when the library is. `library.json` is plain text. Sidecars are copied only on request and are not encrypted. A backup does not hold the original files, cloud credentials, adapter secrets, the identity of the device or mirror schedules.

Limits: Windows, macOS, mobile, a full disk, power loss during the rename and large libraries were not tested. Restored locations still belong to the original device. The desktop app has no screen for restore. The smoke script does not run in CI, because it needs a network namespace.

Checked on 2026-12-27 with 3.19.0 on two Linux computers: backup of 18,500 entries (13 MB) in 1 second, restore into a clean profile in 0.39 seconds with the tags kept, a protected backup with a right and a wrong password, and the refusal to restore over an open library. Still open: Windows, macOS, a full disk and power loss.
