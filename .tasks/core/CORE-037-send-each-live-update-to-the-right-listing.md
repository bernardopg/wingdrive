---
id: CORE-037
title: "Send each live update to the right listing"
status: To Do
assignee: bernardopg
parent: CORE-000
priority: Medium
milestone: M3
sprint: S11
tags: [core, events, cloud, network, bug]
related_tasks: [DESK-110, VOL-011]
last_updated: 2026-12-28
---

## Description

Found in the review of #849 by reading the code:

- `File::from_entry_uuids` names the current device in the path of every file, also for entries of another device (`core/src/domain/file.rs`). A tag or favorite on a file of the home server, set on the laptop, gives that file a path on the laptop in the open listing. A file at the same path on two devices can appear in the listing of the wrong one.
- The same function gives a file of a cloud location a physical path that holds a service URI, such as `gdrive://account/folder/a.jpg`.
- `files.media_listing` looks for a cloud folder by its bare path. The index stores the service URI, so the query fails for each cloud folder and the Media view falls back to the plain listing, without subfolders.
- The web client ignores the filter of a subscription (`packages/ts-client/src/transport.ts`). It gets every event and fetches some listings again after a change anywhere.

## Implementation Steps

- [ ] Take the device of an entry from its volume, and the cloud address from the stored path, in one function that all queries and events use
- [ ] Find a cloud folder by its stored form in `files.media_listing`
- [ ] Compare the device in the client filter (the reverted commit `f4679b864` has the check and its test)
- [ ] Send the filter of a subscription to the server in the web client

## Acceptance Criteria

- [ ] A tag on a file of another device keeps its path, and the file still opens from the listing
- [ ] With the same folder on two devices, a new file appears only in the listing of its device
- [ ] The Media view of an indexed cloud folder shows the photos of its subfolders, and a live update keeps them
- [ ] The web client receives only events that match a subscription
