---
id: CLI-012
title: "Tell the truth about protected libraries in the command line and the docs"
status: To Do
assignee: bernardopg
parent: CLI-000
priority: Low
milestone: M7
sprint: S15
tags: [cli, docs, security, bug]
related_tasks: [SEC-007, SEC-002]
last_updated: 2026-12-26
---

## Description

- `wing library info` and `wing library config show` print "false" for an encrypted library, because the core never sets `encryption_enabled` (`core/src/library/config.rs`)
- `docs/cli/overview.mdx` documents `wing library current` and `wing library close`, which do not exist. `docs/overview/manage-libraries.mdx` describes "Set as Default" and "Enable Sync", which do not exist either
- Job events of other devices always carry a nil library ID, so a subscription for one library never gets them (`core/src/service/network/protocol/job_activity.rs`)

## Implementation Steps

- [ ] Read the protection from `libraries.protection` and remove the unused setting
- [ ] Check each documented `wing` command against the real ones, in a test
- [ ] Send the library ID with remote job events

## Acceptance Criteria

- [ ] Both commands say that a protected library is encrypted
- [ ] A documented command that does not exist fails CI
- [ ] A subscription for one library gets the job events of a paired device
