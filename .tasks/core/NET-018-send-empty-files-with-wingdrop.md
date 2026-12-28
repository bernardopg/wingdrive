---
id: NET-018
title: "Send empty files with Wingdrop"
status: Done
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S11
tags: [networking, wingdrop, bug]
related_tasks: [NET-017, NET-011]
last_updated: 2026-12-27
---

## Description

Found on 2026-12-27 with 3.19.0 on an iPhone XS with iOS 18.7.12, from a Linux computer.

One empty file makes a whole drop fail. A drop of `lap-1.bin`, a text file and an empty `vazio.txt` ended with exit code 6:

```
drop failed: vazio.txt: Failed to calculate checksum: Failed to generate content hash: Empty files cannot have content identity
```

The two other files arrived. The sender tried two more times before it gave up, and in between it said "Paused until iPhone is back" although the phone was connected. `retry` cannot help, because the file stays empty. The same drop without the empty file passed.

The error is `ContentHashError::EmptyFile` (`core/src/domain/content_identity.rs`), raised for the checksum in `core/src/ops/files/copy/strategy.rs`. It is right for the content identity of the index. A transfer needs a checksum for every file.

## Implementation Steps

- [x] Give an empty file a checksum in the transfer, on both sides, and keep the rule for the content identity
- [x] Check the copy between two devices, which uses the same transfer code (2026-12-27, two daemons: `vazio.txt`, a text file and 3 MB arrived with `--verify-checksum`)
- [x] Do not show a file error as a lost connection

## Acceptance Criteria

- [x] A drop of only an empty file, and one with an empty file among others, complete between two 3.20 devices (2026-12-27, two daemons in separate networks, equal checksums)
- [x] A drop to an older version arrives or says which file failed (2026-12-27: an empty file from the Moto with this change arrives on a 3.19.0 laptop. From 3.19.0 to the Moto the drop still fails, because the sender has the defect. It names the empty file, and the text file of the same drop does not arrive either)
