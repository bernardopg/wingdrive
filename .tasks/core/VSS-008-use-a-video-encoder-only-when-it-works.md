---
id: VSS-008
title: "Use a video encoder only when it works"
status: To Do
assignee: bernardopg
parent: CORE-008
priority: Medium
milestone: M9
sprint: S18
tags: [media, sidecars, ffmpeg, jobs, bug]
related_tasks: [VSS-007, JOB-004]
last_updated: 2026-12-29
---

## Description

Found during #859. `detect_hardware_accel` (`core/src/ops/media/proxy/hardware.rs`) takes the first encoder that FFmpeg was built with. A distribution builds FFmpeg with all of them, so a computer without an NVIDIA card gets `h264_nvenc`. Every proxy with the default settings then fails with "Operation not permitted" or a similar message.

## Implementation Steps

- [ ] Encode a few frames with each candidate, and take the first one that works
- [ ] Remember the answer while the daemon runs, and ask again after a failure of the encoder
- [ ] Use the software encoder when no hardware encoder works, or when one fails in the middle of a file
- [ ] Write the encoder that was used to the log of the job

## Acceptance Criteria

- [ ] A proxy with the default settings is made on a computer whose FFmpeg lists an encoder without its hardware
- [ ] The test runs in CI with an FFmpeg that lists such an encoder, or with a stand-in for it
- [ ] The check runs once, not once for each file
