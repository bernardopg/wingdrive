# Public Shares via wingdrive.app

Status: approved by the author on 2026-12-11 (SHARE-001); SHARE-002 onward build against it. Source-of-truth contract between core (this repo) and the wingdrive.app cloud service (separate repo).

The typed contract is the `wing-share-protocol` crate (`crates/share-protocol`). Its tests generate
two files that the wingdrive.app side builds and tests against:

- `docs/design/shares.schema.json`: JSON Schema (draft 2020-12) of every registry, bootstrap and
  guest message, listed under `x-wing-messages`.
- `docs/design/shares-test-vectors.json`: known answers for the token encoding, the share key
  derivation, the challenge nonce, the password proof and the request signature, plus one example
  of every message.

`cargo test -p wing-share-protocol` fails when either file differs from the code. After an
intended change, regenerate them with `WING_UPDATE_SHARE_CONTRACT=1 cargo test -p
wing-share-protocol` and review the diff.

## What this is

A user picks a Wing, file, folder, or multi-selection in their local WingDrive and creates a public share. They get a link of the form `https://wingdrive.app/s/{token}`. Anyone with the link can open it in a browser, browse the listing, and stream/download files. Bytes are served directly from the user's core through an Iroh QUIC connection over an wingdrive.app-operated relay. wingdrive.app never proxies file content.

This document specifies the wire contracts and lifecycle. UX (`SHARE-009` / `SHARE-010`), schema (`SHARE-002`), ops (`SHARE-003`), and protocol handler (`SHARE-005`) tasks build against this spec.

## Decided architecture

- **Bytes path**: direct dial. Browser viewer dials the owner's `iroh::Endpoint` over QUIC, transiting an wingdrive.app relay only when hole-punching fails. Bytes do not flow through wingdrive.app application servers.
- **wingdrive.app responsibilities** (separate repo):
  1. Iroh relay infrastructure (replaces the n0 default relay for hosted clients)
  2. Share registry: maps `token → {node_id, relay_url, public_metadata}`
  3. Viewer SPA served at `wingdrive.app/s/{token}`
  4. User accounts that bind one or more device keys to an `account_id`
- **Core responsibilities** (this repo):
  1. Stored grants and their rules, sync across owner devices ([Stored grants](#stored-grants))
  2. Share CRUD library actions
  3. Guest protocol handler on a new ALPN
  4. Heartbeat + revoke calls to the wingdrive.app registry
- **Trust boundary**: wingdrive.app is treated as untrusted for content confidentiality. It learns the token, the public metadata the owner chose to expose, and the relay-level dial info. It does not learn share contents. Password proofs are HMAC-based; passwords never reach wingdrive.app.

## Actors

```
[Owner desktop]      [wingdrive.app cloud]              [Visitor browser]
    core              registry + viewer            iroh-js + viewer SPA
      |                    |                              |
      | publish share      |                              |
      |------------------->|                              |
      |                    |   GET /s/{token}             |
      |                    |<-----------------------------|
      |                    |   dial info + metadata       |
      |                    |----------------------------->|
      |                    |                              |
      |  QUIC over Iroh relay (ALPN wingdrive/share/1)    |
      |<--------------------------------------------------|
      |     listings, metadata, byte ranges               |
      |-------------------------------------------------->|
```

## Sequence diagrams

### 1. Share creation

```mermaid
sequenceDiagram
  participant UI as Desktop UI
  participant Core as Core (owner)
  participant Reg as wingdrive.app registry
  UI->>Core: CreateShareAction { target, password?, expires_at? }
  Core->>Core: generate 128-bit token, argon2id(password)
  Core->>Core: persist grant with a hash of the token, key store keeps K, log for sync
  Core->>Reg: POST /api/shares { token, node_id, relay_url, public_metadata, password_required, expires_at } (device-signed)
  Reg-->>Core: 201 Created
  Core-->>UI: { url: "https://wingdrive.app/s/{token}" }
```

If `POST /api/shares` fails, the share is still created locally and queued for publish (see SHARE-008). The UI reflects "pending publish" until the registry confirms.

### 2. Share resolution (visitor lands on link)

```mermaid
sequenceDiagram
  participant V as Visitor browser
  participant Reg as wingdrive.app registry
  participant Viewer as Viewer SPA (wingdrive.app)
  participant Core as Core (owner)
  V->>Reg: GET /s/{token}
  Reg-->>V: 200 HTML (viewer SPA) + bootstrap { node_id, relay_url, public_metadata, password_required }
  V->>Viewer: load SPA
  Viewer->>Core: Iroh dial, ALPN wingdrive/share/1
  Note over Viewer,Core: handshake (token, optional password proof)
  Core-->>Viewer: session_ok or session_denied
```

If the owner's core is offline, the viewer renders a "currently unavailable" state. The registry entry remains; the share resolves again as soon as the owner reconnects (the heartbeat refreshes `relay_url`).

### 3. Listing & metadata

```mermaid
sequenceDiagram
  participant Viewer
  participant Core
  Viewer->>Core: ListContents { path: "/" }
  Core->>Core: resolve against share scope; reject traversal
  Core-->>Viewer: entries[]
  Viewer->>Core: GetMetadata { path: "/photo.jpg" }
  Core-->>Viewer: { size, mime, thumb_available }
```

### 4. File streaming

```mermaid
sequenceDiagram
  participant Viewer
  participant Core
  Viewer->>Core: ReadRange { path, offset, length }
  Core-->>Viewer: JSON header { bytes: N } \n N raw bytes
```

`length == null` means "to EOF." Large transfers chunk into multiple `ReadRange` calls driven by the viewer (typically 4 MiB chunks).

### 5. Revocation

```mermaid
sequenceDiagram
  participant UI
  participant Core
  participant Reg
  participant Viewer
  UI->>Core: RevokeShareAction { share_id }
  Core->>Core: set revoked_at, sync to other owner devices
  Core->>Reg: DELETE /api/shares/{token}
  Reg-->>Core: 204
  Core->>Viewer: close in-flight QUIC streams for this token
  Note over Reg: subsequent GET /s/{token} → 410 Gone
```

### 6. Expiry

```mermaid
sequenceDiagram
  participant Core
  participant Reg
  Note over Core: background expiry job (every 1m)
  Core->>Core: select shares where expires_at < now and revoked_at is null
  Core->>Reg: DELETE /api/shares/{token} for each
  Note over Core: handshake also rejects expired tokens cheaply (same row lookup)
```

## Core ↔ wingdrive.app registry protocol (HTTPS)

Base URL: `https://wingdrive.app/api`. All endpoints accept and return JSON. All requests other than the public resolver are authenticated by a detached Ed25519 signature over the canonicalized request body using the device key. The signature, device pubkey, and a request nonce live in headers:

```
X-Wing-Device:    base64(device_pubkey)
X-Wing-Nonce:     base64(16 random bytes)
X-Wing-Signature: base64(ed25519_sign(device_key, "{METHOD} {path}\n{nonce}\n{body_sha256}"))
```

The method is uppercase, the path includes the query string exactly as sent, the nonce is the
`X-Wing-Nonce` header value, and `body_sha256` is the lowercase hex SHA-256 of the body bytes (of
zero bytes for a bodyless `DELETE`). Signing the digest of the received bytes avoids JSON
canonicalization, which two implementations rarely get identical. `registry::signing_payload`
builds the string; the test vectors hold one complete example. The device key is the Ed25519 key
the core already uses as its network identity (`service/network/utils/identity.rs`), so the
registry learns no new identifier.

Rate limited per device key. Replays rejected via nonce cache (5 minute window).

### `POST /api/shares`

Create or upsert a share registration. Idempotent on `token`.

```json
{
  "token": "kf3p7q2x...",          // base32, 26 chars
  "node_id": "iroh node id",       // base32-z
  "relay_url": "https://relay-eu.wingdrive.app",     // required: browsers reach Iroh only through a relay
  "public_metadata": {
    "name": "Iceland Trip",
    "item_count": 142,
    "cover_thumb_url": null,        // optional, see Public metadata section
    "kind": "folder"                // "wing" | "file" | "folder" | "selection"
  },
  "password_required": false,
  "expires_at": "2026-06-01T00:00:00Z"
}
```

Response `201`:
```json
{ "token": "kf3p7q2x...", "resolves_at": "https://wingdrive.app/s/kf3p7q2x..." }
```

Errors: `409 token_conflict` if another device tries to claim a token already bound to a different device pubkey for the same library. Every error answer has the body `{ "code": "...", "message": "..." }` with `code` one of `invalid_request` (400), `bad_signature` (401), `replayed_nonce` (401), `not_found` (404), `token_conflict` (409), `gone` (410), `rate_limited` (429) or `internal` (5xx).

### `POST /api/shares/{token}/heartbeat`

Refresh `relay_url` and `last_seen`. Called on a 10-minute interval while the owner is online, plus immediately on relay change.

```json
{ "node_id": "...", "relay_url": "..." }
```

Response `200 { "next_heartbeat_in": 600 }`.

If the registry returns `404`, the core re-publishes via `POST /api/shares` (covers registry data loss / cache eviction).

### `DELETE /api/shares/{token}`

Revoke. Idempotent. Response `204`. Subsequent public resolution returns `410 Gone`.

### `GET /s/{token}` (public)

Returns the viewer SPA HTML with a bootstrap JSON blob inlined:

```html
<script id="wing-share-bootstrap" type="application/json">
{
  "token": "kf3p7q2x...",
  "node_id": "...",
  "relay_url": "...",
  "public_metadata": { ... },
  "password_required": true,
  "expires_at": "2026-06-01T00:00:00Z",   // optional
  "last_seen_at": "2026-01-01T00:05:00Z"  // optional: last heartbeat, for the offline message
}
</script>
```

If `password_required`, the viewer prompts for the password, dials the core, and walks the challenge–response handshake described below. The registry has no part in password verification.

### `GET /api/shares` (owner)

Authenticated. Returns the device's published shares plus aggregate stats when available:

```json
{
  "shares": [
    {
      "token": "...",
      "first_published_at": "...",
      "last_resolved_at": "...",
      "resolve_count_24h": 12
    }
  ]
}
```

## Viewer ↔ core protocol (Iroh QUIC)

ALPN: `wingdrive/share/1`.

Framing matches the pairing protocol (`core/src/service/network/protocol/pairing/mod.rs`): each frame is a 4-byte big-endian length prefix followed by a JSON body, capped at 1 MiB per frame. Binary payloads are sent as raw bytes immediately following a JSON header frame, without a prefix of their own. `wing_share_protocol::framing` encodes and checks frames. The name follows the other core protocols (`wingdrive/pairing/1`, `wingdrive/filetransfer/1`, `wingdrive/sync/1`); the core reserves it as `SHARE_ALPN` in `service/network/core/mod.rs`.

### Handshake

The visitor opens a QUIC bidirectional stream and sends:

```json
{ "type": "hello", "token": "kf3p7q2x..." }
```

For a tokenless or password-less share, core responds immediately with `session_ok` or `session_denied`.

If the share requires a password, core responds with a challenge:

```json
{ "type": "challenge", "nonce": "base64(48 bytes)" }
```

The nonce is self-validating: `nonce = random16 || unix_ts_be8 || hmac_sha256(server_secret, random16 || unix_ts_be8)[:24]`. The core does not track issued nonces. It re-verifies the inner HMAC and rejects nonces older than 5 minutes, or dated more than 60 seconds ahead for clocks that NTP stepped back. This survives a core restart without losing handshakes in flight. `server_secret` is a random 32-byte value the core keeps in its key store; one per device is enough.

The visitor replies:

```json
{ "type": "auth", "nonce": "...", "mac": "base64(hmac_sha256(K, nonce_bytes))" }
```

where `K = argon2id(password, salt = sha256(token_text)[:16], params = OWASP-2024, output = 32 bytes)` derived locally in the browser. `token_text` is the canonical lowercase token. The password itself never leaves the visitor.

The core's stored value for the share **is** `K`: the raw argon2id output bytes, not a self-contained PHC string with random salt. Using a token-derived salt lets the visitor compute the same `K` without an extra round-trip for salt fetch. The core verifies by recomputing `hmac_sha256(stored_K, nonce)` and comparing in constant time.

Core responds:

```json
{ "type": "session_ok", "session_id": "...", "scope": { "kind": "wing" | "file" | "folder" | "selection", "root": "/" } }
```

or:

```json
{ "type": "session_denied", "reason": "expired" | "revoked" | "bad_token" | "bad_password" | "rate_limited" }
```

The session lives for the duration of the QUIC stream. Re-handshake on reconnect.

### Requests

All paths are visitor-facing virtual paths rooted at `/`. The core resolves them against the share's `target_kind` / `target_ref` and rejects anything escaping scope.

```json
{ "type": "list_contents", "path": "/" }
```
→
```json
{
  "type": "list_contents_ok",
  "entries": [
    { "name": "photo.jpg", "kind": "file", "size": 1048576, "mime": "image/jpeg", "thumb_available": true },
    { "name": "sub", "kind": "folder" }
  ]
}
```

```json
{ "type": "get_metadata", "path": "/photo.jpg" }
```
→
```json
{ "type": "get_metadata_ok", "size": 1048576, "mime": "image/jpeg", "modified_at": "...", "thumb_available": true }
```

```json
{ "type": "read_range", "path": "/photo.jpg", "offset": 0, "length": 4194304 }
```
→ JSON header frame:
```json
{ "type": "read_range_ok", "bytes": 4194304, "eof": false }
```
→ followed by 4194304 raw bytes on the same stream.

`length: null` streams until EOF, chunked into 1 MiB raw frames each preceded by its own `{ "type": "read_range_chunk", "bytes": N, "eof": bool }` header.

### Errors

```json
{ "type": "error", "code": "scope_violation" | "not_found" | "protocol_error" | "internal", "message": "..." }
```

Any `scope_violation` immediately terminates the session. `protocol_error` answers a message the
core does not understand and keeps the session open.

A path is valid when it starts with `/` and none of its segments is empty, `.`, `..`, or contains a
backslash or NUL; a trailing slash is allowed. The core parses every path with
`path::parse_share_path` before any lookup, and a path that fails is a `scope_violation`.
Backslashes are refused instead of read as separators so Windows and Linux owners resolve the same
path the same way.

## Token format

- 128 bits of entropy from a CSPRNG (`getrandom`).
- Encoded base32 using the Crockford alphabet in lowercase (`0-9a-hjkmnp-tv-z`, no padding, no `i`, `l`, `o`, `u`), most significant bits first.
- Yields a 26-character string whose first character is `0` to `7` (26 characters hold 130 bits). Pattern: `^[0-7][0-9a-hjkmnp-tv-z]{25}$`. URL shape: `https://wingdrive.app/s/{token}`.
- Lowercase is canonical because the token is a URL path segment that the registry looks up as an exact string. Parsers accept uppercase and print lowercase. Crockford's decode aliases (`o` for `0`, `i` and `l` for `1`) are refused so each token has one spelling.
- A token grants access, so the core never logs it in full. `ShareToken`'s `Debug` output shows only its first four characters.
- Optional fragment `#k={base64url(key)}` reserved for future client-side end-to-end encryption (`SEC-007`). Fragments are not sent to wingdrive.app by browsers, which preserves zero-knowledge property when used.

## Password handling

- **Storage on core**: `K = argon2id(password, salt = sha256(token)[:16], params)` with `params` per OWASP 2024 (`m=19456 KiB, t=2, p=1`), in the key store of the device that created the share. It is not in the library, its backups or the sync log. The token-derived salt is what lets the visitor compute the same `K` without a salt-fetch round-trip; per-share entropy comes from the token itself. `params` are stored beside `K` so defaults can be rotated without breaking existing shares.
- **Guest handshake** (see Handshake section above): challenge–response with `hmac_sha256(K, nonce)`. The stored `K` is both the verifier and the MAC key. Anyone who reads `K` and knows the token can authenticate to that share. The library holds neither, and its token hash does not reveal the salt, so a copy of the library does not allow a dictionary attack on the password. The HMAC nonce gives single-use proofs, so a proof leaked in transit (compromised browser extension etc.) can't be replayed.
- **Owner-side preview** (the owner verifies their own password before showing it back, etc.): identical computation on a hello-world plaintext.
- **Brute-force resistance**: argon2id memory cost + per-share salt + per-handshake nonce. Core additionally rate-limits handshake failures at 5/minute/token; further failures get `session_denied { reason: "rate_limited" }`.
- **Why not store a separate verifier from the MAC key**: would require a salt-fetch round trip (token → salt) or threading the salt through the wingdrive.app registry bootstrap. The token already carries 128 bits of entropy; using a token-derived salt achieves the same uniqueness without that round trip. `K` is a bearer secret, like any password verifier, which is why it stays out of the library and out of sync.

## Stored grants

SHARE-002 stores grants in `core/src/library/public_share.rs`. The rules, what syncs, how a restored backup is detected and the limits are in [Public Share Grants](../core/library-sync.mdx). Later tasks have to work with these decisions:

- **One check.** `library.public_shares().check(&token)` decides whether a grant is valid: sharing policy, revocation, expiry, clock, restored library and password key. The rows are private to that module. Ask before each read, because an answer is only as fresh as the call.
- **Policy.** A public link needs the `unrestricted` sharing policy. Without it no grant can be created, and existing grants are refused until the policy allows them again. Revoking always works.
- **A grant never gets wider.** The expiry can move earlier, not later. The target, the token and the password do not change. Longer access or another password takes a new share.
- **Only the hash of the token is stored.** `create` returns the token once. The heartbeat and `DELETE` calls to the registry need the token itself, so the device that publishes a share must keep it in its key store, as it does with `K` (SHARE-008). Other devices can revoke the grant, and the publishing device tells the registry when it learns about it.
- **Restored libraries.** On the device that made the changes, a restored library takes its revocations back. On any other computer all grants of a restored library end.

## Public metadata

What wingdrive.app receives at publish time and exposes via the resolver:

| Field | Required | Notes |
|---|---|---|
| `name` | yes | Visitor-visible title. Defaults to the Wing name; user-editable. |
| `item_count` | yes | Top-level item count. |
| `kind` | yes | `wing` / `file` / `folder` / `selection`. |
| `cover_thumb_url` | no | If owner opts in, core pre-uploads a cover thumbnail to wingdrive.app's CDN and returns the URL here. Off by default. |
| `password_required` | yes | Boolean. |
| `expires_at` | no | ISO 8601. Surface in viewer. |

Owner identity (name, email, account_id) is **not** exposed by default. Optional `show_attribution` flag (future) can be added per share.

## Failure modes

- **Owner offline**: registry resolution succeeds but viewer cannot dial. Viewer shows "owner is offline; try again later." Heartbeat resumes on reconnect.
- **Registry outage**: shares already cached by visitors continue to work (the SPA caches `node_id` + `relay_url` for the session). New visitors get the platform error page.
- **Relay outage in one region**: visitor falls back to next-best relay via Iroh's relay map. Owner's next heartbeat publishes the new region.
- **Token collision at create time**: re-roll. With 128 bits this is practically impossible (10^-15 at 10^9 active shares) but the DB unique constraint catches it deterministically.
- **Owner device rotation**: the share is library-scoped and replicates via Sync, so any owner device can serve it. A share with a password is the exception: only the device that created it has `K`. The first device online wins the heartbeat; the registry tracks the most recent `(node_id, relay_url)`. Cross-device handoff is a function of which device's heartbeat is freshest.

## Reserved identifiers

- ALPN: `wingdrive/share/1`
- Action kinds: `shares.create`, `shares.list`, `shares.update`, `shares.revoke` (wire methods `action:shares.create.input` and so on, through `register_library_action!`)
- DB table: `public_shares`
- Sync entity name: `public_share`

## Open items

- **Pre-signed cover thumbnails**: spec'd as a `cover_thumb_url` field, but the upload mechanism (direct PUT to a presigned URL? via the registry?) is deferred to the wingdrive.app repo design.
- **End-to-end encryption** (`SEC-007`): the `#k=` fragment is reserved but the symmetric scheme and key wrapping for multi-recipient shares is out of scope for v1.
- **Resolve analytics**: aggregate `resolve_count_24h` is in the owner API surface but the wingdrive.app implementation will decide its retention and granularity.

## Rationale

- **Direct dial instead of a proxy**: bytes go from the owner's core to the browser, so
  wingdrive.app never holds file content and its cost does not grow with traffic. The price is that
  a share works only while one of the owner's devices is online, which the viewer says plainly.
- **Token as the only link secret**: 128 random bits make guessing pointless, and the token alone
  is enough to resolve a share. Passwords add a second factor the registry never sees.
- **Token-derived salt**: lets the browser derive the key without asking anyone for a salt. Each
  share still has its own salt.
- **Self-validating nonces**: the core keeps no handshake state, so a restart or a second owner
  device cannot strand a visitor halfway through a handshake.
- **Signed digest instead of canonical JSON**: both sides hash the exact bytes on the wire.
- **JSON frames with raw byte payloads**: JSON keeps the control messages easy to inspect and to
  implement in the browser; raw bytes keep file transfer free of base64 overhead.

## Checked against the current code (2026-12-10)

- Iroh 1.6, endpoint ids as `EndpointId`, home relay from `get_relay_url()` in
  `service/network/core/mod.rs`. Pkarr discovery exists, but a browser still needs a relay, so the
  registry keeps `relay_url`.
- Existing ALPNs are `wingdrive/<name>/1`; this protocol follows the same shape.
- Library actions register with `register_library_action!`; the reserved `shares.*` names do not
  collide with existing operations.
- Shared library models sync through `infra/sync` (`Syncable`); `public_share` is a shared model so
  every owner device can revoke a share, and serve one without a password (SHARE-002).

## Versioning

`wingdrive/share/1` is the v1 ALPN. Breaking changes get a new ALPN (`wingdrive/share/2`); minor additions extend the JSON message types in a forward-compatible way (unknown fields ignored, unknown `type` returns a `protocol_error` error frame).
