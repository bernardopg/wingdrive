---
id: ADAPT-032
title: "Write coding session messages as records"
status: To Do
assignee: bernardopg
parent: ADAPT-000
priority: Low
milestone: M8
sprint: S19
tags: [adapters, interface, docs]
related_tasks: [ADAPT-014, ADAPT-028, ADAPT-031]
last_updated: 2026-12-26
---

## Description

ADAPT-028 shows related records, and the coding-sessions adapter still keeps every message inside the session body. This part of ADAPT-028 belongs to the registry repository, `bernardopg/wingdrive-adapters`. A session of the cloud could not reach it.

Two documentation images are also older than the related groups: `docs/public/WingAdapterObsidianItem.webp` has no "Notes" group and `WingAdapterGitHubItem.webp` has no comments.

## Implementation Steps

- [ ] Add `message` records to coding-sessions: `belongs_to = ["session"]`, role, position, time and text, written as lines arrive and deleted with their session
- [ ] Remove the messages from the session body, so that no text is stored twice
- [ ] Release the adapter, with the lowest app version that shows related records
- [ ] Retake the two images with `just doc-images source-obsidian-item source-github-item`

## Acceptance Criteria

- [ ] A coding session lists its messages in order, and a new line of a running session appears after the next sync
- [ ] The database of the source does not grow by the size of the text
- [ ] A search still finds a word that only a message has
- [ ] Both images show the related groups
