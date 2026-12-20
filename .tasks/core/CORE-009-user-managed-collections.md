---
id: CORE-009
title: "Keep manual collections stable across moves"
status: In Progress
assignee: bernardopg
parent: CORE-000
priority: Medium
tags: [core, vdfs, collections, organization]
whitepaper: Section 4.1
milestone: M5
sprint: S11
last_updated: 2026-12-20
depends_on: [SRCH-002]
---

## Outcome

Store membership using durable identities and distinguish missing members from deleted files.

Prerequisites: [SRCH-002](../interface/SRCH-002-save-and-reuse-explorer-searches.md).

## Acceptance test

- [x] Rename and move a member, then remove the collection. The file remains intact and membership never leaks to a second library.

## Engineering notes and existing criteria

## Description

Implement the ability for users to save selections of files into persistent collections. This will provide a flexible way for users to organize their files without being constrained by the file system hierarchy.

## Implementation Steps

1.  Design the database schema for storing collections and their members.
2.  Implement the logic for creating, renaming, and deleting collections.
3.  Implement the logic for adding and removing entries from collections.
4.  Develop a UI/CLI for managing collections.

## Acceptance Criteria

- [x] A user can create a new collection.
- [x] A user can add files and directories to a collection.
- [x] A user can view the contents of a collection.
- [x] A user can remove items from a collection.
