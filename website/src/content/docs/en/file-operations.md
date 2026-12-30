---
title: File operations and undo
description: Copy, move, compress, checksums and the safety rails that protect your data.
order: 5
group: Using WingDrive
---

WingDrive has the full toolbox you expect from a file manager, and it is careful with your data.

## The toolbox

- **Copy To** and **Move To** any location, volume or paired device.
- **Compress** and **extract** archives from the context menu.
- **Templates**: create new files from your templates folder.
- **Dolphin service menus**: your existing KDE service menus show up in the context menu.
- **Open With**, including desktop entries with field codes such as `%f` and `%u`.
- **Permissions** and **SHA-256 checksums** from the Inspector.

<figure class="shot">
<a href="/img/shots/WingContextMenu-1600.webp"><img src="/img/shots/WingContextMenu-1600.webp" srcset="/img/shots/WingContextMenu-800.webp 800w, /img/shots/WingContextMenu-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Context menu with Compress options"></a>
<figcaption>Right-click for the full toolbox: open, rename, compress, copy, duplicate, trash.</figcaption>
</figure>

## Undo

<div class="callout tip">

<p><strong>Made a mistake?</strong> Press <kbd>Ctrl</kbd>+<kbd>Z</kbd> right away. Trash, move, copy over a file, rename and new items all come back.</p>

</div>

Copy, overwrite, move, rename, trash and new folders, files and links are journaled. Press **Ctrl+Z** in the desktop app or the web UI, or run `wing file undo`, to reverse the last one. `wing file history` lists what can still be undone.

- A file that a copy replaces is kept for 7 days in a hidden `.wing-undo-*` folder next to it.
- Undo skips anything that changed since the operation, so it never overwrites newer work.
- The journal lives in each library's job database and is never synced.

## Safety rails

- **Copy preflight** checks free space and conflicts before anything is written.
- **Atomic copies**: files are written under a temporary name and renamed into place. A cancelled or failed copy leaves no truncated file behind and never destroys the file it was replacing.
- **No copies into themselves**: a folder can't be copied into its own subtree.
- **No file lost to its own copy**: `a.txt` and `A.txt` are one name on Windows, macOS and most memory cards. A folder that holds both arrives there with both files, and the second gets a name such as `a (1).txt`.
- **Timestamps** of files and folders are preserved.
- **Symbolic links** are copied, moved and renamed as links.
- **Secure delete** refuses copy-on-write filesystems (btrfs, ZFS, APFS, ReFS, bcachefs), where overwriting in place can't be guaranteed.
- **System mounts** are never ejected.

## Interrupted copies

In builds after 3.20.0, pause a transfer to continue it later. Cancel it to stop the current file. If you replace a cloud file, keep both devices connected until the job ends. If the final report is missing, check the destination before deleting the original. A temporary file does not count as an independent copy.

## Jobs

Long operations run as **jobs** that report progress, can be paused and cancelled, and resume after a restart. Watch them in the job manager or with `wing job monitor`.

A system notification and a sound tell you when a job ends while WingDrive is in the background. **Settings → Notifications** turns either one off, for everything or for one kind of job, such as copies or indexing. Each device keeps its own choices. Jobs that WingDrive starts by itself stay silent unless you turn on **Include automatic tasks**. The web UI plays sounds only, and so does the macOS preview.
