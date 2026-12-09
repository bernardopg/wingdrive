---
id: CORE-029
title: Cloud transfers survive a dropped connection and a daemon restart
status: In Progress
assignee: bernardopg
parent: INTG-000
priority: High
milestone: M5
sprint: S07
tags: [core, cloud, jobs, google-drive, onedrive, reliability]
related_tasks: [INTG-004, CLOUD-004]
last_updated: 2026-12-09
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

- [x] A 1 GB upload to Drive and to OneDrive survives a 60-second network outage and finishes
      without starting over.
- [x] A transfer interrupted by a daemon restart continues by itself, or the UI says it is paused
      and offers to resume it.
- [ ] Tested with the real services on Linux and Windows. Linux with OneDrive done on 2026-12-09;
      Windows and real Drive wait for a release build.

## Log

- 2026-12-09: implemented.
  - `VolumeError::Unavailable` marks a service that cannot be reached (Google and Microsoft network
    errors, OpenDAL temporary errors, failed Graph requests); `is_transient()` also covers
    connection resets and timeouts.
  - `retry_transient` waits 1, 2, 4 ... 30 s for up to `TRANSFER_PATIENCE` (10 minutes). Downloads
    retry each 8 MiB range and continue where they stopped; uploads outside Drive start the file
    again.
  - Drive uploads keep their resumable session: after a failed chunk they ask Google what it stored
    (`Content-Range: bytes */<total>`) and send the rest. The fake Google drops the connection in
    the middle of a chunk four times in `drive_backend_covers_every_volume_operation`.
  - Copies, cloud sync and Google Photos jobs that a restart or crash interrupted resume once cloud
    volumes are mounted (`resume_transfers_interrupted_by_restart`); jobs the user paused stay
    paused. A resumed cloud copy replaces the partial file it was writing (OneDrive leaves a 0 B
    item), keeps files of the source's size, and still refuses other existing files
    (`a_resumed_copy_tells_its_own_files_from_the_users`).
  - Real checks on Linux with OneDrive and a debug build of the branch: a 300 MB upload with the
    daemon killed (`kill -9`) resumed by itself after `wing start` and finished with the right
    SHA-256; a 300 MB upload through a local HTTPS proxy that was down for 60 seconds logged
    "Storage service unreachable, waiting", finished, and the SHA-256 matched.
