---
id: NET-010
title: "Trust chosen devices to send without a prompt"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [networking, wingdrop, security, consent]
last_updated: 2026-12-24
whitepaper: Section 7
depends_on: [NET-005]
---

## Outcome

The user marks one paired device as trusted and its drops arrive without a prompt. Every other device keeps asking.

Prerequisites: [NET-005](NET-005-wingdrop-paired-devices.md).

## Acceptance test

- [x] With two paired senders and one trusted, only the trusted one skips the prompt. Revoking returns it to the prompt for the next offer.
- [x] A grant survives a restart and does not survive unpairing, pairing again or a changed node identity. An unreadable grant store trusts nobody.
- [x] A profile that had the global `auto_accept` on does not trust any device silently after the upgrade, and the user is told what changed.
- [x] A trusted sender cannot write outside the reserved paths, exceed the offered size or count, or read, list or delete files.

## Current state

PR #776 stores encrypted grants on the receiver, tied to the keys of the pairing. A sender cannot grant itself permission.

The global switch is gone from the core, the CLI and every client. `AppConfig::load_from` turns a saved `auto_accept: true`
off, whatever version wrote it, and sets `wingdrop.review_senders`. Desktop, web and mobile tell the user once and lead to the
list of devices. The CLI prints the same note in `wing settings show` and `wing network wingdrop peers`. Nobody is trusted in
place of the switch. The key stays in the file as `false`, so 3.17 can still read it after a downgrade.

One device may have 64 drops, 20,000 items and 16 TiB waiting or arriving, trusted or not. A trusted drop that would leave less
than 1 GiB free asks instead.

Evidence for the acceptance test:

- Two senders, revocation, unpairing and pairing again: `a_trusted_device_skips_the_prompt_until_revoked_or_unpaired` with two
  cores, and `only_the_trusted_pairing_skips_the_prompt` for a second identity under the same device ID.
- Restart, new pairing and an unreadable store: the tests in `core/src/service/wingdrop/trust.rs`.
- Upgrade: `the_global_wingdrop_switch_turns_off_and_leaves_a_notice`, plus the notice tests in `Wingdrop.test.tsx`,
  `WingdropGate.test.tsx` and `apps/cli/src/tests/rpc.rs`.
- Limits of a trusted sender: `trust_lets_a_sender_write_what_it_offered_and_nothing_else` covers writes, size, count and reads.
  No protocol lists folders, and the delete protocol is not registered on the network endpoint.

On 2026-12-24 an isolated `wing-server` started with a profile saved by 3.17 (`auto_accept: true`). The file then said `false`,
the web UI showed the notice once, and "Choose devices" cleared it.

On 2026-12-22, Android build `5930a9d5b` accepted a desktop file without prompting after the user-facing confirmation.
The server still prompted. After revocation the next desktop offer prompted too. Both manual refusals stopped the sends.
The phone was left on manual approval.

## Technical design

- The grant is local to the receiver. No peer message and no library sync can create or read it.
- Reading the grant and accepting the offer happen under one guard, so nothing is accepted after a revocation returns.
- Auto-accepted drops use the same reservation, limits and receipts as prompted ones, and always leave a visible notice.
- Turning on trust shows its effect: the folder used, that anyone holding that device can send, and how to revoke.

## Implementation steps

- [x] Add per-device trust to the core with list and set operations, and remove the global switch from the clients
- [x] Define and test the migration of `auto_accept: true`
- [x] Bind grants to the pairing and clear them on unpair and repair
- [x] Limit concurrent offers, items and bytes per device, trusted or not
- [x] Regenerate the TypeScript and Swift types
- [x] Expose the switch in desktop, web, mobile and CLI through the same operations
