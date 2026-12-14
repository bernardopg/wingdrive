---
id: SHARE-002
title: "Persist scoped grants and revocation history"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: High
tags: [sharing, database, sync]
related_tasks: [SEC-007]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
depends_on: [SEC-007]
---

## Outcome

Define a stable grant ID, owner, target identity, expiry and revocation marker. Protect secret material separately.

Prerequisites: [SEC-007](../core/SEC-007-per-library-encryption-policies-for-public-sharing.md).

## Acceptance test

- [ ] Migrate an existing library, replay older events after revocation and restore a backup. No expired grant becomes valid again.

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

- [ ] Migration applies cleanly on existing libraries
- [ ] `PublicShare` rows sync across paired devices in the same library
- [ ] Schema supports Space, single Entry, and arbitrary Path targets
- [ ] Token field has DB-level uniqueness constraint
