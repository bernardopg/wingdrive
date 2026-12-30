---
id: INDEX-017
title: "Keep folders and inner disks right in the index"
status: To Do
assignee: bernardopg
parent: INDEX-000
priority: High
milestone: M3
sprint: S11
tags: [index, sync, volume, search, bug]
related_tasks: [INDEX-015, LSYNC-026]
last_updated: 2026-12-28
---

## Description

Found by reading during #853, and older than it:

- **Sync stops.** A folder that was deleted and created again on one device has a new UUID. Another device still has the old row under that name, and the unique index refuses the new one. The catch-up of that device then stops each time. #853 solved this for files only (`core/src/infra/db/entities/entry.rs`).
- **The index loses entries.** A disk inside a location that was never on record, and is away, loses its entries when a full scan finds other files (`core/src/ops/indexing/phases/processing.rs`).
- Registering a watch saves the present disk of a location also when none was on record. A location whose disk is away then gets the system disk, and stays unavailable when its own disk returns (`core/src/ops/indexing/handlers/persistent.rs`).
- A changed file keeps its old content identity, so nothing hashes it again (`update_entry` in `core/src/ops/indexing/database_storage.rs`, `link` in `core/src/ops/indexing/processor.rs`). This happens after a shallow scan and after an event of the watcher. An edited file can then show as redundant while the only other copy is the old version. Confirmed in #860.
- A folder listing sorted by type is sorted by name (`core/src/ops/files/query/directory_listing.rs`), and `wing search files --sort-field` does not offer the type.
- `docs/core/locations.mdx` says that macOS has no mount table, but the code reads one.

## Implementation Steps

- [ ] Show each defect with a test that fails on the old code
- [ ] Let a peer take a folder that was created again, and keep what the user gave to the files in it
- [ ] Leave the entries of an inner disk alone when the scan cannot tell that it is there
- [ ] Save the disk of a location only when its own files show that it is the right one
- [ ] Drop the content identity of a file whose size or time changed
- [ ] Sort a folder listing by type, offer the type in `wing`, and correct the documentation

## Acceptance Criteria

- [ ] A folder that is deleted and created again with the same name arrives on the other device, and the sync goes on
- [ ] A full scan with an inner disk away keeps the entries of that disk
- [ ] A location whose disk was away while the watch started is available when the disk returns
- [ ] A file that changed is hashed by the next content scan, also after a shallow scan
- [ ] A file that changes while it is watched gets its new content identity on this device and on its peers, and does not count as redundant because of its old one
- [ ] A listing sorted by type groups the files by type in both directions, in the app and in `wing`
