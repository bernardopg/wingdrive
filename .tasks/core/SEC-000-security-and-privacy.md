---
id: SEC-000
title: "Define library and sharing trust boundaries"
status: To Do
assignee: bernardopg
priority: Medium
tags: [security, epic, partial]
milestone: M7
sprint: S10
last_updated: 2026-12-22
whitepaper: Section 7
---

## Outcome

Document local database, credentials, remote sessions and guest access as separate boundaries.

Resume from the evidence below. This work was partially complete in S09 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Map each boundary to one positive test, a denial test and recovery evidence. Record residual plaintext and metadata exposure explicitly.

## Engineering notes and existing criteria

## Description

Architectural components designed to ensure user data remains private and secure. Foundational elements are in place, but advanced features are pending. This epic tracks all tasks related to security and privacy.

## Child Tasks

- [x] [SEC-002](SEC-002-database-encryption.md): SQLCipher for at-rest library encryption
- [x] [SEC-005](SEC-005-secure-credential-vault.md): Secure credential vault
- [x] [SEC-008](SEC-008-repository-security-gates.md): CodeQL setup, secret scanning and repository rulesets
- [ ] [SEC-004](SEC-004-rbac-system.md): Enforce library roles at operation boundaries
- [ ] [SEC-006](SEC-006-certificate-pinning.md): Certificate rotation and recovery for managed endpoints
- [ ] [SEC-007](SEC-007-per-library-encryption-policies-for-public-sharing.md): Which protected libraries may share content
- [ ] [SEC-011](SEC-011-protected-restore.md): Restore a protected library on a clean profile

## Planning review, 2026-12-22

Moved from S08 to S10 with SEC-011. The child list named tasks that no longer match their IDs, so it now follows the task files.
The audit log of the old list has no task of its own. ACT-002 covers recovery receipts, not a chained log. The trust boundary
of Wingdrop is defined in [NET-010](NET-010-trust-chosen-devices-to-send-without-a-prompt.md).
