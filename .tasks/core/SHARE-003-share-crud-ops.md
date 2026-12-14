---
id: SHARE-003
title: "Create and revoke grants through typed operations"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: Medium
tags: [sharing, ops]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
depends_on: [SHARE-002]
---

## Outcome

Validate owner authority, scope and expiry before issuing a grant. Redact tokens from history and errors.

Prerequisites: [SHARE-002](../core/SHARE-002-public-share-schema.md).

## Acceptance test

- [ ] Test repeated create requests, double revoke and a non-owner attempt. Apply one effective revocation and preserve unrelated grants.

## Engineering notes and existing criteria

## Description

Library operations for managing shares from the desktop client. Each action is registered via `register_library_action!` and reached by the interface through the existing JSON-RPC daemon transport (`core/src/infra/daemon/rpc.rs`) — no separate router wiring needed.

## Implementation Steps

1. Ops under `core/src/ops/shares/`:
   - `CreateShareAction` (`shares.create`) — generate token, hash password, persist row, trigger publish (SHARE-008)
   - `ListSharesAction` (`shares.list`) — filter by space / by device / all
   - `UpdateShareAction` (`shares.update`) — change expiry, password, permissions, metadata
   - `RevokeShareAction` (`shares.revoke`) — set `revoked_at`, push revocation to wingdrive.app
2. Token generation: 128-bit CSPRNG → base32, collision-check at insert
3. Password handling: argon2id — add a `password` module to `crates/crypto` (the crate currently exposes only BLAKE3); thin wrapper over the `argon2` crate exposing `hash(password) -> PasswordHash` and `verify(password, hash) -> bool`
4. Register each action with `register_library_action!`; type metadata is picked up automatically by the inventory-based extractor
5. Authorization: only owner-class devices can create/revoke shares; enforced at op layer

## Acceptance Criteria

- [ ] All four ops have unit tests covering happy path and auth boundary
- [ ] Tokens are cryptographically random and uniqueness-enforced
- [ ] Password updates re-hash with fresh salt
- [ ] Revoking a share blocks subsequent guest access (verified in SHARE-005 tests)
