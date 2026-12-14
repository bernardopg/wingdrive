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
last_updated: 2026-12-14
depends_on: [SEC-007]
---

## Outcome

Define read, write, administrative and guest permissions at the daemon boundary. Default unknown actions to denial.

Prerequisites: [SEC-007](../core/SEC-007-per-library-encryption-policies-for-public-sharing.md).

## Acceptance test

- [ ] Use two libraries and rotate a role mid-session. Verify direct RPC and background jobs enforce identical permissions.

## Engineering notes and existing criteria

## Description

Implement a granular Role-Based Access Control (RBAC) system for team and enterprise collaboration. This system will be built upon the `Action System` to control permissions for all operations.

## Implementation Steps

1.  Design and implement database tables for `roles`, `permissions`, and `user_groups`.
2.  Integrate a permission check into the `ActionManager::dispatch` flow that runs before an action is executed.
3.  Develop logic for defining standard roles (e.g., `Viewer`, `Contributor`, `Manager`) and assigning them to users for specific libraries or locations.
4.  Implement APIs for managing roles and permissions.

## Acceptance Criteria

- [ ] A `Viewer` can read data but cannot execute write actions (e.g., `FileCopy`, `FileDelete`).
- [ ] A `Contributor` can execute write actions but cannot manage library settings or permissions.
- [ ] An administrator can define custom roles with specific permissions.
