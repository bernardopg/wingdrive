---
id: VSS-007
title: "Finish the options and cancellation of derivative jobs"
status: To Do
assignee: bernardopg
parent: CORE-008
priority: Medium
milestone: M9
sprint: S18
tags: [vss, jobs, media, bug]
related_tasks: [VSS-002, VSS-006]
last_updated: 2026-12-26
---

## Description

Found by VSS-002 and not changed there:

- Cancelling a media job waits until its current file ends. It took 6.7 s with a generator of 8 s (`core/src/infra/job/manager.rs`)
- A paused job fails as a whole when one of its files was deleted meanwhile
- OCR stores `[OCR placeholder ...]` as the text of the file (`core/src/ops/media/ocr/mod.rs`)
- `media.thumbnail` ignores `paths` and `quality` and covers the whole library
- The thumbnail job skips HEIC, TIFF, AVIF and SVG, but a regeneration makes thumbnails of them
- `regenerate` and `preset` of the proxy job have no effect, nor has `reprocess` of transcripts and splats
- Speech reads its models from the default data folder, not from the one of the daemon
- The source of a derivative is the first file with that content, also on another device or an unplugged disk
- Previews are served as `immutable` for a year, so a browser can keep the old file after a recipe change

## Implementation Steps

- [ ] Stop the current file when a job is cancelled, and never hold the lock of all jobs while waiting
- [ ] Skip a file that is gone and go on with the others
- [ ] Store no text until OCR has an engine
- [ ] Make each option work or remove it
- [ ] Choose a source that this device can read

## Acceptance Criteria

- [ ] A cancelled proxy job stops its encoder within one second
- [ ] A resumed job finishes when one of its files was deleted
- [ ] No file has placeholder text in search
- [ ] A new recipe version shows in an open browser after a reload
