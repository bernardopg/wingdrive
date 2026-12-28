# Next work

Use the [milestone progress table](ROADMAP.md#progress) for totals and the [sprint calendar](ROADMAP.md#sprint-calendar) for dates. Change status and priority in each task. The board reads those fields directly.

This list has open work only, in the order of the [current sprint](sprints/S08.md) and the next three. Updated 2026-12-28.

## Finish Wingdrop on the phones (S08)

[NET-008](core/NET-008-send-files-between-any-two-paired-devices-with-wingdrop.md) groups this work under M10. Interrupt it only for data loss or a broken upgrade.

- [MOB-022](mobile/MOB-022-send-accept-and-decline-drops-on-android-and-ios.md) Send, accept and decline drops on Android and iOS
- [MOB-024](mobile/MOB-024-stop-the-network-tab-from-flickering-on-every-refresh.md) Stop the Network tab from flickering on every refresh
- [MOB-023](mobile/MOB-023-recover-drops-when-the-app-leaves-and-returns-to-the.md) Recover drops when the app leaves and returns to the foreground
- [MOB-027](mobile/MOB-027-keep-the-test-iphone-and-android-phone-controllable-for-qa.md) Keep the test iPhone and Android phone controllable for QA

## Beside it, in the free slot

- [UI-002](interface/UI-002-notification-and-sound-settings-per-kind.md) Notification and sound settings per kind of task
- [DEV-009](core/DEV-009-show-the-task-board-from-the-home-server-read-only.md) Show the task board from the home server, read-only

## Prove it on four devices (S09)

Use the [device matrix](../docs/ci/wingdrop-device-matrix.md).

- [NET-017](core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) Verify Wingdrop in twelve directions on four devices
- [NET-016](core/NET-016-measure-wingdrop-throughput-and-remove-the-largest-cost.md) Measure Wingdrop throughput and remove the largest cost
- [MOB-025](mobile/MOB-025-open-a-device-profile-with-status-settings-and-quick-actions.md) Open a device profile with status, settings and quick actions
- [MOB-026](mobile/MOB-026-send-to-a-device-from-the-system-share-sheet.md) Send to a device from the system share sheet
- [DEV-010](core/DEV-010-update-what-the-cooldown-held-back.md) Update what the cooldown held back

## Protect what is already shared and copied (S10)

- [SEC-014](core/SEC-014-give-a-paired-device-only-what-its-owner-chose.md) Give a paired device only what its owner chose
- [SEC-016](core/SEC-016-recover-a-library-when-its-managers-are-lost.md) Recover a library when its managers are lost
- [FILE-015](core/FILE-015-deliver-a-delete-to-another-device.md) Deliver a delete to another device and report its result
- [LSYNC-026](core/LSYNC-026-lose-no-change-of-a-peer-during-a-catch-up.md) Lose no change of a peer during a catch-up
- [LSYNC-030](core/LSYNC-030-send-the-whole-state-of-a-library.md) Send the whole state of a library
- [RED-001](core/RED-001-verified-second-copy.md) Protect a single-copy file on another volume

## Close known defects (S11)

[S11](sprints/S11.md) lists the smaller ones by area.

- [CLI-014](core/CLI-014-keep-each-instance-apart-in-every-command.md) Keep each instance apart in every command
- [CORE-039](core/CORE-039-address-the-right-device-when-two-share-a-slug.md) Address the right device when two of them share a slug
- [FILE-013](core/FILE-013-report-names-that-differ-only-in-case-when-a-folder-is-copied.md) Report names that differ only in case when a folder is copied
- [FILE-016](core/FILE-016-keep-every-file-of-a-cloud-folder.md) Keep every file of a cloud folder that is copied to a disk
- [FILE-014](core/FILE-014-never-replace-a-version-nobody-saw.md) Never replace a version that nobody saw
- [LSYNC-028](core/LSYNC-028-merge-changes-of-one-record-field-by-field.md) Merge changes of one record field by field
- [INDEX-017](core/INDEX-017-keep-folders-and-inner-disks-right-in-the-index.md) Keep folders and inner disks right in the index
- [CORE-036](core/CORE-036-make-a-library-on-an-smb-share-safe-or-refuse-it.md) Make a library on an SMB share safe, or refuse it
- [VOL-010](core/VOL-010-keep-a-location-and-its-disk-together.md) Keep a location and its disk together when a path changes
- [CORE-035](core/CORE-035-close-the-gaps-around-opening-and-deleting-a-library.md) Close the gaps around opening and deleting a library
- [CORE-038](core/CORE-038-stop-needless-statistics-and-protect-libraries-from-a-reset.md) Stop needless statistics and protect shared libraries from a reset
- [FILE-012](core/FILE-012-count-every-file-of-a-folder-from-another-device.md) Count every file of a folder that comes from another device
- [FILE-017](core/FILE-017-finish-a-move-to-an-unknown-disk-and-stop-a-pull-at-once.md) Finish a move to an unknown disk and stop a pull at once
- [FILE-018](core/FILE-018-keep-unfinished-copies-private-and-out-of-the-index.md) Keep unfinished copies private and out of the index
- [FILE-011](core/FILE-011-replace-a-file-with-a-folder-on-another-device.md) Replace a file with a folder on another device
- [CORE-040](core/CORE-040-look-up-entries-by-path-on-one-device-only.md) Look up entries by path on one device only
- [CLI-015](core/CLI-015-finish-the-details-of-named-instances.md) Finish the details of named instances and small CLI defects

The other open tasks wait in their sprint, S10 to S19. See [AUDIT.md](AUDIT.md) before updating completion counts.
