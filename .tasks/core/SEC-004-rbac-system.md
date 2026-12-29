---
id: SEC-004
title: "Enforce library roles at operation boundaries"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: Medium
tags: [security, enterprise, collaboration]
whitepaper: Section 7.4
milestone: M7
sprint: S15
last_updated: 2026-12-28
depends_on: [SEC-007, SEC-014]
---

## Outcome

Enforce the roles viewer, editor and manager for every session at the daemon boundary. Default unknown actions to denial.

Prerequisites: [SEC-007](../core/SEC-007-per-library-encryption-policies-for-public-sharing.md).

## Acceptance test

- [ ] Use two libraries and rotate a role mid-session. Verify direct RPC and background jobs enforce identical permissions.

## Engineering notes and existing criteria

## Description

Give each account of the server one of the three roles of the access design, for a whole library or for one folder, and check it before every action and query. The decision function and the records come from [SEC-014](SEC-014-give-a-paired-device-only-what-its-owner-chose.md); this task adds no second system of roles.

## Implementation Steps

1.  Let a grant of SEC-014 name an account of the server as well as a device.
2.  Call the decision function of SEC-014 before each action and query of a session, and again when a background job writes for that session.
3.  Let a manager give, change and take the role of an account, in the interface and with `wing access`.
4.  Keep the accounts that exist in `WING_AUTH` today working, and tell the owner once that they have full access.

## Acceptance Criteria

- [ ] A viewer can read data but cannot run write actions, for example `FileCopy` and `FileDelete`.
- [ ] An editor can run write actions but cannot change library settings or access.
- [ ] A manager can give, change and take the role of an account, and a session that is open follows the change.
- [ ] An account without a role for a library gets no name, count, file or change of it. An action that is not known is refused.

## Scope after the access design (2026-12-27)

The roles are viewer, editor and manager, and [SEC-014](SEC-014-give-a-paired-device-only-what-its-owner-chose.md) checks them for paired devices. This task applies the same check to the sessions of the server: today every account in `WING_AUTH` has full access. Custom roles wait until somebody needs them. Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md).
