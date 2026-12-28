---
id: SEC-016
title: "Recover a library when its managers are lost"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: High
milestone: M7
sprint: S10
tags: [security, recovery, mobile, crypto]
related_tasks: [SEC-014, SEC-013, SEC-011]
last_updated: 2026-12-28
---

## Description

SEC-014 lets managers decide who has access to a library. When all managers are lost or stolen, somebody has to be able to take over, and finding one device must not be enough for it.

The owner decided on 2026-12-28 to have several ways: a second manager, a recovery phrase, and the phone as an option. The design adds approvals by several devices or people, a recovery file, and a new library from a copy as the last resort.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), section "Recovery".

## Implementation Steps

- [ ] Make, check, use and replace a recovery phrase of 24 words, and a recovery file or printed QR code with an optional password
- [ ] Let chosen devices and people approve a recovery together, with the number that is needed
- [ ] Let a phone be an approver, or a manager when the owner turns it on, with a key that asks for fingerprint, face or code
- [ ] Start a new library from a copy when no way is left, and keep tags, notes and file records
- [ ] Show the ways on the library page, and warn when the loss of one device would leave none
- [ ] Add `wing access recovery` for a server without a screen
- [ ] Look at security keys and passkeys, and open a task if they are worth it

## Acceptance Criteria

- [ ] After all managers are gone, each way alone gives the owner control on every remaining device
- [ ] A thief with one manager device who removes everybody loses control after the recovery
- [ ] A recovery gives back, with one confirmed list, the access that a removed manager took from other devices and people
- [ ] One manager alone cannot add, replace or remove a recovery method or name another manager, also not after it removed the other managers. One manager alone may do this only while the library has never had a second manager nor a recovery method
- [ ] The app asks for a recovery way when a second manager is named
- [ ] A phrase that was replaced no longer works, also on a device that was offline
- [ ] No phrase, file content or key appears in a log, an event, a synchronized record, a backup or a crash report
- [ ] The phone asks for its owner at each signature, checked on a real iPhone and a real Android phone
