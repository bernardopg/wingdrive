---
id: SHARE-002
title: "Persist scoped grants and revocation history"
status: Done
assignee: bernardopg
parent: SHARE-000
priority: High
tags: [sharing, database, sync]
related_tasks: [SEC-007, LSYNC-026, SEC-013]
milestone: M7
sprint: S15
last_updated: 2026-12-27
whitepaper: Section 5.6
depends_on: [SEC-007]
---

## Outcome

Define a stable grant ID, owner, target identity, expiry and revocation marker. Protect secret material separately.

Prerequisites: [SEC-007](../core/SEC-007-per-library-encryption-policies-for-public-sharing.md).

## Acceptance test

- [x] Migrate an existing library, replay older events after revocation and restore a backup. No expired grant becomes valid again.

## Engineering notes and existing criteria

## Description

Database entity and sync support for `PublicShare`. Shares are owner-scoped within a library and sync across the owner's devices so any device can serve the share when online.

## Implementation Steps

1. New entity `core/src/infra/db/entities/public_share.rs`:
   - `id` UUID, `token` (unique, indexed)
   - `target_kind` enum: `Space` | `Entry` | `Path`
   - `target_ref` (UUID or WingPath, depending on kind)
   - `password_hash` nullable, `password_kdf_params` nullable
   - `expires_at` nullable, `revoked_at` nullable
   - `permissions` bitfield (read, download, list)
   - `created_at`, `created_by_device`, `last_published_at`
   - `public_metadata` JSON (name override, cover image entry id)
2. Migration under `core/src/infra/db/migration/`
3. Implement `Syncable` trait so share metadata flows across owner's devices in the library
4. Indexes: `token` unique, `(target_kind, target_ref, revoked_at)`, `(expires_at)`

## Acceptance Criteria

- [x] Migration applies cleanly on existing libraries
- [x] `PublicShare` rows sync across paired devices in the same library
- [x] Schema supports Space, single Entry, and arbitrary Path targets
- [x] Token field has DB-level uniqueness constraint

## Evidence (2026-12-26)

Merged in #830 at a26a73e. Checked at 1e8bbcaf4 on Linux.

The model is in `core/src/library/public_share.rs`. A grant only moves toward less access: its expiry can move earlier, and a revocation never goes away. Two copies therefore join to the same result in any order. Each device also remembers every grant in its key store, outside the library and its backups, and a grant that it does not remember is over. `PublicShares::check` is the only way to a valid grant.

| Item | Proof |
|---|---|
| Migrate, replay older events after a revocation, restore a backup | `cargo test -p wing-core --test public_share_test -- --test-threads=1`, `no_ended_grant_comes_back_in_an_upgraded_library` |
| The migration applies and can be taken back | `database_migration_test`, `public_shares_are_added_to_an_existing_library_and_can_be_taken_back` |
| Rows sync between devices | Every sync case of the suite, over a transport in memory |
| A Wing, an entry and a path as target | `an_expiry_only_moves_earlier_and_never_reopens_a_grant` |
| The token is unique | The migration test. The table holds a hash of the token |
| No token or password in files, logs, events and messages | `secrets_stay_out_of_files_logs_events_and_messages` |

The build without each rule, one at a time, fails at least one test.

What differs from the notes above, and binds the next SHARE tasks:

- An expiry never moves later. Longer access takes a new grant.
- The password key stays on the device that created the grant, so only that device can serve a grant with a password.
- A library restored on another computer ends all its grants, on every device.
- `permissions`, `public_metadata` and `last_published_at` were left out. The first has no use while shares are read only, the others belong to SHARE-008.

Limits: no operation creates a grant yet. Two physical devices, a real network, Windows, macOS and phones were not tested. A device can serve a revoked grant until it learns about the revocation, which [LSYNC-026](LSYNC-026-lose-no-change-of-a-peer-during-a-catch-up.md) makes shorter. How the key store itself is protected is in [SEC-013](SEC-013-protect-the-device-key-or-say-how-it-is-stored.md).

Checked on 2026-12-27 with 3.19.0: pairing, library sync and the sharing policy, switched off and on again, between two computers and an Android phone on a real network. No grant was tested, because nothing creates one yet.
