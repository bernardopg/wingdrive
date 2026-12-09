---
id: CORE-029
title: Cloud transfers survive a dropped connection and a daemon restart
status: To Do
assignee: bernardopg
parent: INTG-000
priority: High
milestone: M5
sprint: S07
tags: [core, cloud, jobs, google-drive, onedrive, reliability]
related_tasks: [INTG-004, CLOUD-004]
last_updated: 2026-12-08
---

## Description

Found in the INTG-004 round of 2026-12-08 with the packaged 3.13.1 build.

- Windows 11 VM, Google Drive: the network adapter was disabled for 40 seconds while a 1 GiB file
  uploaded. The resumable upload failed with "Network error talking to Google: error sending
  request for url (https://www.googleapis.com/upload/drive/v3/files?uploadType=resumable...)" and
  the copy job went straight to `Failed`. `wing job resume` refuses a failed job, so the whole
  upload starts again from zero.
- Linux, `wingdrive-bin` 3.13.1: after the daemon was killed in the middle of a 1.1 GB upload and of
  the same download, both jobs came back as `Paused` and only continued after `wing job resume`.
  Both then finished with the right SHA-256, but nothing tells the user that a transfer is waiting.

## Implementation Steps

1. Retry network errors in cloud copies with backoff, and wait for the network to return (Drive
   resumable sessions can continue from the last byte Google acknowledged; OneDrive upload
   sessions the same).
2. Keep the upload session URI in the job state so a resumed job continues the same session.
3. Resume cloud copy jobs that were running when the daemon stopped, or show them as waiting in
   the job list and notifications.

## Acceptance Criteria

- [ ] A 1 GB upload to Drive and to OneDrive survives a 60-second network outage and finishes
      without starting over.
- [ ] A transfer interrupted by a daemon restart continues by itself, or the UI says it is paused
      and offers to resume it.
- [ ] Tested with the real services on Linux and Windows.
