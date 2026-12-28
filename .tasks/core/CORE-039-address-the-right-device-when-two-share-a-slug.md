---
id: CORE-039
title: "Address the right device when two of them share a slug"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: High
milestone: M3
sprint: S11
tags: [core, device, addressing, data-loss, bug]
related_tasks: [CLI-014, CORE-037]
last_updated: 2026-12-28
---

## Description

Found during the review of #858 by reading the code. No test has shown it yet.

**Data loss.** An address such as `local://thinkpad/home/ana/a.txt` names a device by its slug. The slug comes from the name of the device, so two devices of one library can have the same one. `WingPath::is_current_device` (`core/src/domain/addressing.rs`) compares only the slug. An address of the other device then counts as local.

`wing file delete` with such an address deletes the file at the same path on this device. Every other operation that asks the same question has the same defect.

## Implementation Steps

- [ ] Prove the wrong target with a test: two devices, one slug, and a file at the same path on both
- [ ] Resolve a slug against the devices of the library, and refuse an address that fits more than one
- [ ] Give each device of a library its own slug, also when two devices join while they are apart
- [ ] Keep saved addresses valid when a slug changes, or say which ones are not

## Acceptance Criteria

- [ ] No operation acts on a local file for an address of another device
- [ ] An address that fits two devices ends in an error that names both, and changes nothing
- [ ] Two devices with the same name are addressed separately in the CLI and in the apps
- [ ] Libraries from 3.20.0 that already hold two equal slugs open and can be used
