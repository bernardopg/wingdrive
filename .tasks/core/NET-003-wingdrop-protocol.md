---
id: NET-003
title: "Receive from an unpaired nearby device with consent"
status: In Progress
assignee: bernardopg
parent: NET-000
priority: Medium
tags: [networking, wingdrop, sharing, p2p]
whitepaper: Section 4.5
milestone: M4
sprint: S09
last_updated: 2026-12-20
depends_on: [FSYNC-007]
---

## Outcome

NET-005 already handles paired peers. Limit the new flow to short-lived local discovery, explicit identity confirmation and a single offered transfer.

Prerequisites: [FSYNC-007](../core/FSYNC-007-two-host-fetch.md).

## Acceptance test

- [x] Test accept, decline, expiry and retry with two unpaired devices. Decline writes nothing and acceptance grants no library access or permanent pairing.

## Verification, 2026-12-20

At 251f674d6, run `python3 scripts/tests/two_host_nearby.py HOST LOCAL_IPV4 REMOTE_IPV4`
with the Linux debug CLI on two physical hosts. No daemon or profile is required.
A pending offer expired. Declining and entering a wrong code left the receiver
directory unchanged. A file created just before approval survived the attempted
transfer. A new invitation accepted one file with matching SHA-256. Replaying
the invitation failed. Only the binary and expected output remained.

The first expiry run left the sender waiting for an idle timeout. Closing the
ephemeral endpoint on every exit fixed it. The CLI needs a private IPv4 address
and a trusted channel to compare the invitation and sender code. This test
does not cover mobile or permanent pairing.

## Desktop interface

Open Wingdrop from the desktop sidebar. Send and Receive use the bundled CLI
with a temporary endpoint. Paired devices remain available on a separate tab.
The native picker controls the source or destination path.

Run `bun test packages/interface/src/windows/Wingdrop.test.tsx` for invitation
validation, approval, decline, expiry, progress, window cleanup and paired mode.
The two-host script also exercises the desktop JSON protocol. On two Linux hosts
it verified that no file existed before approval, the final digest matched,
both endpoints reported completion and cancellation stopped the receiver.
These checks exercise the React component and the transport separately.
