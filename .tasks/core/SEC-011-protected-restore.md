---
id: SEC-011
assignee: bernardopg
parent: SEC-000
tags: [vdfs, sec]
title: "Restore a protected library on a clean profile"
status: To Do
milestone: M7
sprint: S10
priority: High
last_updated: 2026-12-22
whitepaper: Section 7.1
depends_on: [SEC-002]
---

## Outcome

Use a disposable password-protected library with tags, search vectors and job history. Inventory what the supported backup actually includes.

Prerequisites: [SEC-002](../core/SEC-002-database-encryption.md).

Start with [scripts/tests/library_encryption_smoke.py](../../scripts/tests/library_encryption_smoke.py), [core/src/ops/libraries](../../core/src/ops/libraries).

## Acceptance test

- [ ] Restore offline to a second profile. Compare UUIDs, tags and file references. Wrong or missing credentials and truncated backups must preserve the source and any existing destination.

## Delivery steps

1. Use throwaway secrets and two isolated profiles. Take a consistent supported backup and record its manifest.
2. Restore to an empty destination with networking disabled. Check protected databases, source availability and rebuildable derivatives separately.
3. Repeat with invalid inputs. Document recovery boundaries, including whether original file bytes need a separate backup.

## Planning review, 2026-12-22

Moved from S08 to S10 because Wingdrop (M10) takes S08 and S09. Priority and scope are unchanged. No restore was attempted.
