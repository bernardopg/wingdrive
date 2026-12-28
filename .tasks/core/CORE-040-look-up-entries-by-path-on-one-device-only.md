---
id: CORE-040
title: "Look up entries by path on one device only"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: Medium
milestone: M3
sprint: S11
tags: [core, search, delete, watcher, bug]
related_tasks: [CORE-037, CORE-039, INDEX-017]
last_updated: 2026-12-28
---

## Description

Found by CORE-037 (#862) and confirmed in its review by reading the code. Two devices of one library often have the same folder path, such as `/home/sam/photos`. CORE-037 gives one owner to each entry for listings and events (`owner_sql` and `PathResolver::find_folder` in `core/src/ops/indexing/path_resolver.rs`). These lookups still compare only the path text:

- **Last copies before a delete** (`last_copy_census` in `core/src/ops/files/query/preflight.rs`). It takes the files of another device at the same path as targets of the delete. With the same photos on the laptop and the home server, a delete on the laptop says that the last copy goes, although the server keeps one. The number of files is too high as well.
- **Search in a folder** (`core/src/ops/search/filters.rs` and two conditions in `core/src/ops/search/query.rs`). It also returns the files of another device at that path.
- **File watcher** (two lookups in `core/src/ops/indexing/handlers/persistent.rs`). It can read the inode of an entry of another device, and then takes a rename for a delete and a new file.
- **Verify** (`core/src/ops/indexing/verify/action.rs`). `index.verify` takes the first location whose path contains the folder, on any device.
- **Library filter of events** (`EventFilter` in `core/src/infra/daemon/types.rs`). `library_id` does not narrow resource events, because they carry no library. A client that sends it gets the events of all open libraries.

## Implementation Steps

- [ ] Limit each lookup to the device that the path names, with the functions of CORE-037
- [ ] Decide whether resource events carry their library, or whether the clients stop sending that filter

## Acceptance Criteria

- [ ] With one folder on two devices, a delete on one of them does not count the files of the other as targets, and a copy on the other device counts as a copy
- [ ] A search in a folder returns only files of the device of that folder
- [ ] A rename keeps the identity of the file when another device has the same path
- [ ] `index.verify` checks the location of the named device
- [ ] The library filter of a subscription works for resource events, or no client and no document names it
