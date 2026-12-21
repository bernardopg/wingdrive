# Desktop audit on Linux

The 2026-12-13 audit used a separate data directory and named instance on
Linux. The client runs in WebKitGTK under Xvfb with software rendering and
Brazilian Portuguese labels. No personal library was opened by the test.
The comparison uses the same NTFS directory and the same library on both
sides of the upgrade.

## Search integrity (DESK-101)

A Seagate BUP Slim held 100,003 files in the root and 100 directories. Each
directory contained 999 invoice files and one auditoria file. The three
additional auditoria files were in the root. After the initial shallow scan
with dabcd2c1a, the daemon stopped. During downtime the test changed one
file, renamed another, removed a third and added a fourth. Startup recovery
scanned the root and skipped 100 unchanged directories.

![Stale terms](../images/desktop-search.svg)

[Direct, background and FTS row counts](desktop-search.csv)

| Term | Old FTS rows | Repaired FTS rows | Expected |
| --- | ---: | ---: | ---: |
| auditoria | 104 | 103 | 103 |
| auditoria-original | 1 | 0 | 0 |
| auditoria-renomeado | 1 | 1 | 1 |
| auditoria-remover | 1 | 0 | 0 |
| auditoria-novo | 1 | 1 | 1 |

Both search APIs returned the renamed file under its previous name before
the upgrade. The deleted row was already absent from returned files but
still present in FTS. After migration, direct and asynchronous calls agreed
on ordered IDs for all five terms with a limit of 120. For each term,
compare the IDs with the current entries and run the following read on a
disposable copy, binding a quoted prefix such as `"auditoria-original"*`.

```sql
SELECT rowid FROM search_index WHERE search_index MATCH ?;
```

The migration uses the previous name and extension to delete the old
tokens. It rebuilds from entries inside the same transaction. The first
open can therefore take longer and require extra disk space. The live test
also created livecheckalpha.txt, renamed it to livecheckbeta.md and deleted
it. The watcher removed the old term and the replacement term after the
corresponding operations.

## Location inspector (DESK-102)

The native test saved Content mode and enabled skipping hidden files, then restarted the client and daemon. Both settings persisted. The live watcher included showaudit.txt and skipped .hideaudit.txt.

Select an indexed local folder and open Indexing. Choose a depth and change
an exclusion. Confirm the values through `wing --format json location list`,
switch tabs, restart and check again. The six choices use the indexer's
supported switches. An override stores a snapshot for this location. Reset
returns to inherited rules. Changing settings does not start a destructive
cleanup of existing entries. Run a new scan to apply depth changes.

DESK-105 adds local job history, owner and directory access checks and a
review of custom patterns before rescan. Run `python3 scripts/tests/location_review.py`
with the debug CLI and daemon. It creates a disposable library, changes a
pattern, checks live events and restarts the daemon before removing the rule.
The historical timestamps remain visible below the job list.

## Explorer and drives (DESK-103 and DESK-104)

Start at 1400 by 750 and open a search. Resize to 1024 by 700 and 768 by 500
with filters expanded. Check the search field, clear action, filter scrolling
and first result. Restore the wide layout. DESK-106 tracks additional display
and keyboard tests.

The internal SSD at /mnt/devcache changed from External to System with
Secondary volume type. The mounted USB drive remained External. The audit
did not request ejection of a system disk. Physical hotplug and power-off
remain in DESK-099.

![The compact search and inspector at 768 by 500](../images/desktop-compact.png)

![Activity, device and indexing tabs after restarting](../images/desktop-inspector.png)

Two final captures of typing and resizing in Xvfb showed 59.8 fps with two
dropped frames near capture startup, then 60.0 fps over 572 frames with
zero drops. The recorder and software rendering are part of these numbers.
They do not establish a frame budget on other hardware.

## Final verification

With the updated daemon stopped, the test renamed auditoria-renomeado.txt
to auditoria-final.md, removed auditoria-novo and created auditoria-fim.txt.
Startup recovery scanned one directory and skipped 100. Direct and background
searches each returned zero matches for both retired names, one for each new
name and 103 for auditoria. The test removed its temporary library and USB
fixture and unmounted the drive.

The focused runs passed 108 Bun tests, 22 Rust search tests (including
location policy reload and rescan), nine Linux volume tests and one migration
test. The workspace TypeScript check and focused Clippy check passed.

## Native window checks, 2026-12-21

Run the debug desktop host with a disposable daemon instance, profile and two
folders. The screenshots use test files only. The Linux display runs separately
from the user's session.

- Weston Wayland at 1440 × 900 (1×) and 1040 × 720 (2×) reproduced a clipped
  title area and content after a change of scale. The restored window fit at
  both sizes after the fix. A compositor may choose its own position.
  The disconnected monitor case uses a synthetic display list.
- Weston GL reported Intel Iris Xe. Scrolling the Appearance page after
  resizing Settings to 650 × 430 gave 262 requestAnimationFrame callbacks
  in 4200 ms, 16 ms median, 17 ms p95, zero gaps above 25 ms. This measures
  callback timing during one scroll, not compositor presentation or an FPS
  guarantee. The two scale checks used Pixman.
- With GTK on Xvfb, open two Explorer windows in the same library. Drag
  Notes.txt to the second window. Confirm Copy once. One job completed and
  both 11-byte files had the same SHA-256. Change the destination, repeat
  the drag and press Escape. Both distinct contents survived. Removing write
  permission on the destination blocked the preview. Ctrl+Shift+W closed
  both views and kept the daemon alive.
- Press F3 to split the window, then Tab to move focus. The device cards
  used viewport breakpoints even inside a narrow pane. They now use the
  pane width. Check the Windows controls and macOS traffic lights separately.

## Windows 11 VM

The debug Windows shell was cross-compiled with cargo-xwin. The VM ran it
with a separate profile and its installed 3.14.0 daemon and runtime DLLs.
This checks native UI interactions, not the installer or the new daemon.
At 1280 × 800, F3 split the folder view and Tab displayed keyboard focus.
Changing the Windows display scale from 100% to 125% hid the inspector
and kept both panes accessible. Maximizing, restoring and returning to
100% recovered both panes and the status bar. Ctrl+Shift+W hid the main
window. The first launch at 100% put the status bar behind the taskbar,
so placement now uses native inner and outer dimensions for decorations.
A clean WebView2 profile confirmed that the rebuilt shell opened above the taskbar at 100%. No macOS run is included.

## Shared controls

Use a visible label with each field. Pass an error state to Input or TextArea
so assistive technology can announce an invalid value. Tab moves between
controls and Escape reaches the dialog. Keep a destructive action disabled
until validation succeeds. While an async submit runs, a second click or
Enter must not enqueue another request. When the dialog closes, restore focus
to its opener if that element still exists and no other dialog took over.
Use an accessible name on Slider and a unique label for each radio item.
Run the Dialog, controls and overlays suites separately under Bun.


## Automatic appearance sync

On Linux, an isolated desktop instance under Weston applied Nord and Portuguese,
then Light and English after a change to the shared file. The local baseline
advanced after the daemon confirmed each change. The test used a local folder
and simulated the other desktop's write. It did not measure cloud delivery.

For future changes to shared controls, rebuild both wingdrive-primitives and
wingdrive-ai with Bun and check the committed dist directories. Test library
actions with the library ID as the third argument to execute.

## Keyboard and persistence checks for PR #756

On Linux, run the controls, overlays, Dialog, Toast and layout files separately
with Bun. Use Tab to reach the numeric value. Arrow keys step, Home and End
reach the limits, Enter or Space starts editing, Escape cancels and Enter
commits. Both keys restore focus. Tab leaves the field. Clearing a search
returns focus to its input. Tab buttons skip disabled targets and close
buttons during arrow navigation. Icon actions use the common controls catalog.

The native test fixture used the production components in a Linux WebKit
window with 540 and 340 pixel content widths. Inspect light and Nord colors,
label wrapping, visible focus and the disabled states. The fixture is separate
from the Explorer layout. This check does not certify screen reader output.

Run the Explorer context test after changing view preferences. A saved store
alone cannot prove the visible tab uses the restored values. For daemon
preferences, run the concurrent settings test after any change to the
read, modify and save sequence. Verify the saved fields after shutdown.

## Display changes and focus on December 21

The isolated GTK session used two [Weston outputs at 1×](native/dual-1x.webp).
After maximizing Explorer, stop the session and replace both virtual outputs
with [one 1040 × 720 output at 2×](native/single-2x.webp). The temporary
diagnostic overlay lists monitor names and scale factors followed by the
native and stored maximize flags. Both flags stayed true. The title bar
and bottom controls remained reachable. The compositor chose the position.
This exercised virtual output removal. Physical unplugging remains untested.
The [Wayland zoom check](native/wayland-zoom.webp) used a temporary 125%
WebKit zoom on the 2× output. The split view check injected F3 and Tab
into the WebView. X11 covered native keyboard delivery. The headless
compositor had no hardware keyboard seat.

In [two X11 windows](native/newpair758.webp), select separate files in the
same folder and rename one. Start a 16,000-file copy with checksum verification.
Alternate focus 28 times and press Ctrl+W in the second window. The
[surviving Explorer](native/newsingle758.webp) kept its folder and selection.
The running copy reached 100%. A recursive comparison found no differences.
The [drop preview](native/drop.webp) shows the earlier transfer check.

Additional captures from the earlier desktop audit show [Wayland at 1×](native/wayland-1x.webp),
[Windows at 100%](native/win-100.webp), [125%](native/win-125.webp),
[keyboard focus](native/win-final-tab.webp) and [zoom](native/win-final-zoom.webp).

## macOS window controls

On macOS 26.7.3, both the app and daemon ran from the Intel 3.16.1 DMG
with an isolated instance. The [native controls](native/mac-controls.webp)
minimized the window, entered and left full screen and hid the window on
close. Restoring from the Dock after minimization preserved the test folder.
After closing the window, both processes stayed alive. Clicking the app
icon in the Dock twice activated the menu bar but left Explorer hidden.

Repeat the last step on the rebuilt app. With no visible windows, the
Dock should restore the main window. With a visible Explorer, the app
should leave that window in front. The release run predates this fix.

## Administrator retry on Windows 11

Run the binaries extracted from the 3.16.1 x64 installer without elevating
Explorer. Paste proof.txt into a disposable folder under Program Files.
[Access denied](native/denied758.webp) offers Retry as administrator.
Declining [the UAC prompt](native/uac758.webp) left the folder empty.
The original failure remained visible in 3.16.1. The dialog regression test
now verifies cancellation, an explicit retry and no completion callback.
Accepting a new prompt produced one eight-byte file with the source SHA-256.
No wing-elevate process remained after either attempt.

The account used a filtered administrator token. Repeat with a standard
account and a rebuilt installer to verify the credential prompt, changed
destination and updated cancellation text. The publisher is unsigned
pending REL-001.

### Standard account retry on Windows 11, 2026-12-21

The isolated Windows 11 VM ran the helper from the 3.16.1 NSIS package.
The copy on the host and the one in the guest had SHA-256
`50bf461729e5ecbb6ac6b684374797d78f167b3208e54ae2628d246379c36f12`.
Get-AuthenticodeSignature reported NotSigned. The UAC dialog showed
an unknown publisher.

A temporary member of Users started the helper with the RunAs verb
from the interactive session. Dismissing the first credential prompt
left protected directory A empty. A probe without the bundled VC runtime
stalled at startup and was stopped. After restoring the installer DLLs,
changing the target to protected directory B required fresh credentials.
The helper returned completed, A stayed empty and B contained one file.
Both the source and copy had SHA-256
`e5e37df8f7bb96ee9c0e5d8b436a544b19d336078a4a7dca1316cd814c746d09`.
No helper remained. The temporary account, profile, scheduled task and
test directories were removed.

This exercised the packaged helper. FileOperationModal.test.tsx checks
the cancellation text and retry separately, using a simulated platform.
The 22 tests in that file and both adminRetry suites passed. Repeat the
full Explorer flow on a signed build before claiming publisher trust.
