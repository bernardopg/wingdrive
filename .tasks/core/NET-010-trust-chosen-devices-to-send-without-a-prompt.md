---
id: NET-010
title: "Trust chosen devices to send without a prompt"
status: In Progress
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, wingdrop, security, consent]
last_updated: 2026-12-22
whitepaper: Section 7
depends_on: [NET-005]
---

## Outcome

The user marks one paired device as trusted and its drops arrive without a prompt. Every other device keeps asking.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [ ] With two paired senders and one trusted, only the trusted one skips the prompt. Revoking returns it to the prompt for the next offer.
- [ ] A grant survives a restart and does not survive unpairing, pairing again or a changed node identity. An unreadable grant store trusts nobody.
- [ ] A profile that had the global `auto_accept` on does not trust any device silently after the upgrade, and the user is told what changed.
- [ ] A trusted sender cannot write outside the reserved paths, exceed the offered size or count, or read, list or delete files.

## Current state

`WingdropConfig` in `core/src/config/app_config.rs` has one `auto_accept` switch for every paired device, applied in
`handle_wingdrop_message`. It is off by default. There is no choice per device.

An uncommitted change for this task was present in the shared checkout on 2026-12-22. It has no review, test record or merge yet, so nothing here is checked. It adds `core/src/service/wingdrop/trust.rs`, which stores grants encrypted with the device key, bound to the
pairing, and never synced.

## Technical design

- The grant is local to the receiver. No peer message and no library sync can create or read it.
- Reading the grant and accepting the offer happen under one guard, so nothing is accepted after a revocation returns.
- Auto-accepted drops use the same reservation, limits and receipts as prompted ones, and always leave a visible notice.
- Turning on trust shows its effect: the folder used, that anyone holding that device can send, and how to revoke.

## Implementation steps

- [ ] Add per-device trust to the core with list and set operations, and remove the global switch from the clients
- [ ] Define and test the migration of `auto_accept: true`
- [ ] Bind grants to the pairing and clear them on unpair and repair
- [ ] Limit concurrent offers, items and bytes per device, trusted or not
- [ ] Regenerate the TypeScript and Swift types
- [ ] Expose the switch in desktop, web, mobile and CLI through the same operations
