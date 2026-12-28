---
id: SEC-015
title: "Share one folder with another person"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: Medium
milestone: M7
sprint: S15
tags: [security, network, sharing]
related_tasks: [SEC-014, SEC-004, SHARE-005, SHARE-006]
last_updated: 2026-12-27
---

## Description

The owner of a home server gives one folder to another person, who sees nothing else. That person is a guest: the device that has the folder answers each request, and no copy of the library database leaves it. Reuse the folder scope of public shares.

Design: [Library access and shared editing](../../docs/design/library-access-and-shared-editing.md), approved on 2026-12-28.

## Implementation Steps

- [ ] Add persons, which group devices and browser accounts
- [ ] Answer listings, previews, search and files of one folder and what is below it, without the names of anything else
- [ ] Let an editor add, change and delete files in the folder, with the checks of FILE-014
- [ ] Show a folder of another person as a place in the desktop, web and phone apps

## Acceptance Criteria

- [ ] A guest with one folder sees no name, count or search result from outside it, also not through a link or a relative path
- [ ] A guest who is removed during a copy gets no further data
- [ ] The owner sees who has access to a folder and since when
