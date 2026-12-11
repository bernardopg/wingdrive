---
id: SHARE-001
title: "Design: Share Architecture & Wire Protocols"
status: Done
assignee: bernardopg
parent: SHARE-000
priority: High
milestone: M4
sprint: S07
tags: [sharing, design, protocol, cloud, upstream-backlog]
last_updated: 2026-12-11
---

## Description

Produce the contracts between core, wingdrive.app, and the browser viewer. This is the source-of-truth design that both repos build against.

## Scope

1. **Sequence diagrams** for: share creation, share resolution (visitor lands on link), file listing, file streaming, share revocation, share expiry.
2. **Wire protocol: core ↔ wingdrive.app registry** (HTTPS / signed requests)
   - `POST /api/shares` — `{token, node_id, relay_url, public_metadata, password_required, expires_at}`
   - `POST /api/shares/{token}/heartbeat` — refresh relay address
   - `DELETE /api/shares/{token}` — revoke
   - `GET /s/{token}` — public resolver returning dial info to the viewer
   - Authenticated via device-key signature; rate-limited per device
3. **Wire protocol: browser viewer ↔ core** (over Iroh QUIC, new ALPN `sd/share/1`)
   - Capability handshake (token + optional password proof)
   - `list_contents(path)` — directory listing scoped to share root
   - `get_metadata(path)` — file metadata
   - `read_range(path, offset, length)` — byte range stream
   - All requests gated by share scope on the core side
4. **Token format**: 128-bit CSPRNG → base32 (no padding, no ambiguous chars). URL shape: `https://wingdrive.app/s/{token}`. Optional `#k={key}` fragment reserved for client-side decryption keys (never sent to server).
5. **Password handling**: argon2id hash stored on core. Password proof = HMAC over server-issued challenge nonce; password never sent in cleartext.
6. **Public metadata**: name, item count, optional cover image, password_required flag. Owner identity is NOT exposed by default.

## Deliverables

- `docs/design/shares.md` with diagrams and protocol specs
- ALPN string reserved for guest protocol
- API schema (typed Rust structs + JSON schema) shared between core and wingdrive.app

## Acceptance Criteria

- [x] Design document covers all six sequence diagrams listed above
- [x] Wire protocols are typed and machine-checkable on both sides
- [x] Token / URL / password protocols are specified with rationale
- [x] Design is approved before SHARE-002+ begins

## WingDrive triage (2026-10-16)

Inherited from upstream Spacedrive. It belongs to multi-device integration (M4 in
`.tasks/ROADMAP.md`), which starts only after M2 and M3. Re-check the design against current
WingDrive code before pulling it into a sprint.

## Log

- 2026-12-10: design re-checked against the current code and the contract made executable.
  - `docs/design/shares.md` has the six sequence diagrams (creation, resolution, listing and
    metadata, streaming, revocation, expiry), the registry and guest protocols, token, URL and
    password rules, a Rationale section and a "Checked against the current code" section. Spacedrive
    names are gone: the ALPN is `wingdrive/share/1`, like `wingdrive/pairing/1`, and the share kind
    is `wing` instead of `space`.
  - New crate `crates/share-protocol` (`wing-share-protocol`): typed registry requests and answers,
    the viewer bootstrap, guest requests and responses, frame encoding with the 1 MiB limit, path
    parsing that refuses escapes, token encoding (lowercase Crockford base32, 26 characters),
    Argon2id share key, self-validating challenge nonces, password proofs and the request signing
    payload. 23 unit tests.
  - Machine-checkable on both sides: the crate generates `docs/design/shares.schema.json` (JSON
    Schema 2020-12 of every message) and `docs/design/shares-test-vectors.json` (known answers for
    every cryptographic step plus one example of every message), and its tests fail when either
    file drifts. wingdrive.app validates against the same two files.
  - `SHARE_ALPN` is reserved in `core/src/service/network/core/mod.rs`; the endpoint does not accept
    it until SHARE-005.
- 2026-12-11: the author approved the design and asked to close the task after reviewing the
  summary of #713 (contract crate, schema, test vectors and `docs/design/shares.md`). SHARE-002 and
  the tasks after it build against `crates/share-protocol` and the two generated files.

