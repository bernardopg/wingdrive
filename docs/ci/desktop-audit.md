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
