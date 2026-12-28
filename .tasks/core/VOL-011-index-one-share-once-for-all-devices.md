---
id: VOL-011
title: "Index one share once for all devices"
status: To Do
assignee: bernardopg
parent: VOL-000
priority: Medium
milestone: M7
sprint: S15
tags: [volume, network, location, sync]
related_tasks: [VOL-008, CORE-036, LSYNC-028]
last_updated: 2026-12-27
---

## Description

Two computers that add the same network share get two locations, with two entries per file. The entries of a location belong to one device. That fits a disk and not a share.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), proposed on 2026-12-27.

## Implementation Steps

- [ ] Recognize one share on all computers by server and share name, after VOL-008
- [ ] Let a volume belong to the share, and store on each device only its own way to it
- [ ] Let one device index at a time, with a lease that expires
- [ ] Open a file by the own path of the device, or over WingDrive when it has none
- [ ] Join the locations that exist twice, and keep their tags

## Acceptance Criteria

- [ ] Two computers with the same share show one location, and each file once
- [ ] The computer that indexes is switched off, and changes on the share still arrive through another one
- [ ] A tag set on one computer is on the same file on the other one
