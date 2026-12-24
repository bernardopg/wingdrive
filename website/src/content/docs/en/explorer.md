---
title: The Explorer
description: Views, search, Quick Preview, tabs, dual pane, terminal and keyboard shortcuts.
order: 4
group: Using WingDrive
---

The Explorer is where you spend your day. It is built to be fast with a keyboard and calm to read.

## Views

Explorer remembers your view and sort direction when you reopen a folder.
In the tab bar, use Left and Right to move focus, Home and End to reach the
first and last tabs, and Enter to switch. Shift+F10 opens the context menu
on a focused menu trigger.

| View | Best for |
|---|---|
| **Grid** | Mixed folders, with thumbnails and the Inspector beside them |
| **List** | Code and documents: sortable columns, expandable folders, Git emblems |
| **Columns** | Moving through deep trees |
| **Media** | Photo and video folders |
| **Size** | Finding what takes up space |

<div class="shots">

<figure class="shot">
<a href="/img/shots/WingListView-1600.webp"><img src="/img/shots/WingListView-1600.webp" srcset="/img/shots/WingListView-800.webp 800w, /img/shots/WingListView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="List view of a project with expanded folders and Git emblems"></a>
<figcaption>List: sortable columns, expandable folders and Git emblems. On the desktop, F4 opens a terminal below the view.</figcaption>
</figure>

<figure class="shot">
<a href="/img/shots/WingColumnView-1600.webp"><img src="/img/shots/WingColumnView-1600.webp" srcset="/img/shots/WingColumnView-800.webp 800w, /img/shots/WingColumnView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Column view"></a>
<figcaption>Columns: move through deep trees.</figcaption>
</figure>

</div>

<div class="shots">

<figure class="shot">
<a href="/img/shots/WingMediaView-1600.webp"><img src="/img/shots/WingMediaView-1600.webp" srcset="/img/shots/WingMediaView-800.webp 800w, /img/shots/WingMediaView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Media view of a photo folder"></a>
<figcaption>Media: photo and video folders.</figcaption>
</figure>

<figure class="shot">
<a href="/img/shots/WingSizeView-1600.webp"><img src="/img/shots/WingSizeView-1600.webp" srcset="/img/shots/WingSizeView-800.webp 800w, /img/shots/WingSizeView-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Size view"></a>
<figcaption>Size: see what takes up space.</figcaption>
</figure>

</div>

Group a folder into sections by kind or date, show or hide hidden files (Ctrl+H) and filter the current folder (Ctrl+Shift+F).

## Quick Preview

Press **Space** on a file to preview it without opening another app: images, video, audio, PDF, text and code.

## Search

The search bar looks across every indexed location. Refine results by **kind**, **extension**, **size**, **date** and **hidden files**. The counts cover the whole result, not just the first page.

<figure class="shot">
<a href="/img/shots/WingSearch-1600.webp"><img src="/img/shots/WingSearch-1600.webp" srcset="/img/shots/WingSearch-800.webp 800w, /img/shots/WingSearch-1600.webp 1600w" sizes="(max-width: 960px) 100vw, 760px" width="1600" height="1102" loading="lazy" alt="Search results with kind, extension, size and date filters"></a>
<figcaption>Search with filters. Counts cover every match.</figcaption>
</figure>

### Combine terms and filters

Try `"tax report" AND NOT old OR invoice`. The quotes keep spaces together. AND joins terms before OR, so this also finds invoices that do not contain “tax report”. Use uppercase operators. Inside quotes, type \" for a literal quote. Expressions match file names including extensions. Switch to keyword search before combining terms this way.

Add `kind:image`, `size:1MB..5MB` or `date:2026-01-01..` to filter the entire expression. Dates use UTC modification time. Both limits are inclusive. A kilobyte is 1,024 bytes. Remove a conflicting filter before applying a range.

### Searches and collections

Open the bookmarks button next to Search. Enter a name to save the current search or create a collection from selected files and folders. To rename one, enter the new name and choose Rename. A saved search keeps its original sort, filters and indexed root. If that root is unavailable, reconnect it or save a replacement from another folder.

A collection stores entry IDs. Open it to resolve current paths or remove an unavailable member. Deleting a collection leaves the files in place. These lists stay in the current library database on this device.

Recent searches start disabled. Choose how many to retain, then press Enter in the search field to remember a query. Use the recent searches list with the arrow keys. Clearing it affects only the open library. Turning history off also clears it. Locked libraries must be opened before their lists are available.

## Tabs, dual pane and terminal

- **Tabs**: Ctrl+T opens one, Ctrl+W closes it, Ctrl+Shift+T reopens the last.
- **Side panels**: drag the edge of the sidebar or the Inspector to resize it, or focus the edge and use the arrow keys. Double-click the edge to reset it. WingDrive keeps the widths on this device and hides a panel while the window has no room for it.
- **Dual pane**: F3 splits the Explorer in two, to copy and compare side by side.
- **Docked terminal**: F4 shows a terminal under the view that follows the folder you are in. Shift+F4 opens your own terminal there. Pick the command in **Settings**; empty uses `xdg-terminal-exec`, `$TERMINAL` or an installed terminal.

## Git

In a repository, files and folders carry emblems for modified, added, untracked and ignored states, so the list view doubles as a quick `git status`.

## Tags

Tags organize without moving files. Press Alt+G to enter tag mode, then 1–9 and 0 toggle your first ten tags on the selection. Escape leaves tag mode.

## Keyboard shortcuts

On macOS, read Ctrl as Cmd.

| Action | Shortcut |
|---|---|
| Command palette | Ctrl+Shift+P |
| Settings | Ctrl+, |
| Quick Preview | Space |
| Rename | F2 |
| Open selection | Enter |
| Inspector | Ctrl+I |
| Focus path bar | Ctrl+L |
| Back / forward / parent | Ctrl+← / Ctrl+→ / Ctrl+↑ |
| Copy / cut / paste | Ctrl+C / Ctrl+X / Ctrl+V |
| Duplicate | Ctrl+D |
| Undo | Ctrl+Z |
| Move to trash / delete permanently | Delete / Shift+Delete |
| New folder / new file | Ctrl+Shift+N / Ctrl+Alt+N |
| Select all / invert / by pattern | Ctrl+A / Ctrl+Shift+I / Ctrl+S |
| Refresh | F5 |
| Hidden files | Ctrl+H |
| Dual pane | F3 |
| Terminal | F4 |
| New window | Ctrl+N |
| Close all Explorer windows | Ctrl+Shift+W |

## Desktop preferences

Window sizes follow the scale of the available display. Closing all Explorer
windows keeps background jobs running. In Settings, Library opens creation,
encrypted libraries and sync setup. To delete a different library, check the
directory and type its exact name. This deletes the entire library directory.

Privacy lets you clear recent searches or turn history off for this library.
Saved searches remain available.

In Appearance, enable automatic sync and choose the same synchronized folder
on each desktop. Keep WingDrive open. It checks every ten seconds and uses
the theme and language in `wingdrive-appearance.json`, creating it on first
setup if absent. Use a folder already shared by your sync service.

If both desktops change the same setting differently, sync pauses. Import
from that folder to keep the shared version or publish to keep this desktop's
version. Stopping sync leaves the file in place. Accounts, permissions and
history stay local.

## Folder mirrors

Open **Folder mirrors** and pair two indexed folders on this device. The arrow
points to the destination. Review the paths and conflicts before copying.
By default, extra files stay in the destination. If you choose to remove them,
WingDrive keeps them with previous versions on that volume. Leave space for
the copies and retained versions.

Use **Generation history** to check completion or restore previous files.
Cancel requests a stop at the next checkpoint. After an interruption, recover
the pending mirror before starting another one. Unlinking folders leaves the
files on disk and removes access to the pair’s history.

### Schedule new files

After a verified manual copy, open **Schedule new files**. Choose an interval
from 1 to 1440 minutes. Leave the daemon running with the library open.
Changes in the source can trigger an earlier check. After downtime, WingDrive
checks once for missed intervals.

Automatic copies keep destination-only files. A difference between two files
stops the batch for review. Compare the two BLAKE3 digests, then approve the
replacements or cancel to keep both versions in place. The preview shows
where the previous file will be retained. Resolve file and folder type
differences yourself and review again.

Restoring a generation, changing the indexing rules or cancelling an active
copy stops scheduling. Verify the folders before enabling it again.
