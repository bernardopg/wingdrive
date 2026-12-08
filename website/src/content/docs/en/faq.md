---
title: FAQ
description: Short answers to common questions.
order: 12
group: Advanced
---

## Is WingDrive free?

Yes. WingDrive is free and open source under the Apache License 2.0.

## Does WingDrive upload my files anywhere?

No. Indexing, thumbnails and search run on your machine. Data travels only between devices you pair yourself, end-to-end encrypted, or to cloud services you connect.

## Does it collect telemetry?

No. There is no account, no telemetry and no central server.

## Does adding a location move or copy my files?

No. A location is indexed where it is. WingDrive only changes files when you ask it to: copy, move, rename, delete.

## What happens when I unplug a drive?

Its files stay in the index, so you can still search them and see their metadata. Opening a file needs the drive, or another copy with the same content identity.

## Can I undo a mistake?

Copy, overwrite, move, rename, trash and new folders, files and links can be undone with Ctrl+Z or `wing file undo`. A file replaced by a copy is kept for 7 days.

## Which platforms are supported?

Linux and Windows 10 and 11 are supported. Macs with Apple silicon or Intel processors get a preview `.dmg`, signed ad hoc and not notarized until milestone M3. Android is supported, with an ARM64 APK available in [Releases](https://github.com/bernardopg/wingdrive/releases/latest).

## Why does Windows warn about the installer?

Tagged releases use Authenticode when signing credentials are configured. Windows SmartScreen may warn on builds without Authenticode signing. Verify the file against `SHA256SUMS`.

## How do I report a bug or ask for a feature?

Open an [issue](https://github.com/bernardopg/wingdrive/issues/new/choose) or start a [discussion](https://github.com/bernardopg/wingdrive/discussions) on GitHub.

## How can I support the project?

Use it, report what breaks and spread the word. [Sponsoring on GitHub](https://github.com/sponsors/bernardopg) keeps development going.
