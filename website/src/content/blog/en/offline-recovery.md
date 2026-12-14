---
title: "Why could search still find a deleted file?"
description: "A test with 100,003 files on a USB disk showed how old names survived offline recovery in the search index."
date: "2026-12-14"
category: tests
---

We stopped the daemon, renamed one file, deleted another, edited a third and added a new one. At startup WingDrive scanned the root and skipped all 100 unchanged directories. Search still returned the old name.

## Counting files missed part of the problem

A query for `auditoria` found 104 FTS5 references for 103 files. We also queried each name individually. Two obsolete references remained searchable, one for the previous name and another for the deleted file. The overall count hid part of the problem.

## How we checked the fix

Before adding a new name, the SQLite trigger now tells FTS5 which terms belonged to the previous version. The first open after upgrading rebuilds the existing index. Allow time and disk space for this step on large libraries.

We repeated the changes with the daemon stopped. Direct and background searches both found the expected 103 results. Neither returned the two retired names. We used an isolated Linux library and an NTFS disk that stayed connected throughout the test.

[See the results table and Explorer screenshots](https://github.com/bernardopg/wingdrive/blob/8adc3c8/docs/ci/desktop-audit.md).
