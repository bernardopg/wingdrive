---
title: "WingDrive 3.19.0: you decide what leaves a library"
description: "A sharing policy for each library, complete backups, related records in your sources, and WingDrive on older processors."
date: "2026-12-26"
category: releases
---

A password protects a library on disk. It did not say where an open library could send its content. Now each library has a sharing policy: off, paired devices or unrestricted.

**A library with a password shares nothing until you choose.** That includes the ones you already have, so their sync pauses after the update. Open **Settings > Library** and choose **Paired devices** to continue. Changes you make before that are not lost. They sync once you allow it.

## Back up what you organized

`wing library export` writes a complete backup of an open library: the index, tags, search data and history. `wing library restore` makes a new library from it, without a network. A library with a password stays encrypted. The backup does not hold your files, so keep copying those as you do today.

## Follow a record to the next one

Open a comment from GitHub and go to its issue. Open a note from Obsidian and see which notes link to it. Each record opens in place, and going back returns you to your search. The search also finds words while you type them, and says when a source last synced.

## Your disks stay where they are

Unplugging a disk no longer deletes its locations, index and tags. The location shows as offline and catches up when the disk returns. WingDrive also says how sure it is about the type of a disk and why, and you can correct it.

## It starts on older computers

WingDrive now runs on 64-bit processors without SSE4.1, such as the AMD Phenom II. The desktop app also recognizes its own daemon when a WingDrive server runs on the same computer.

If several computers open the same library folder, update all of them before you use it again. [Read the upgrade guide](https://github.com/bernardopg/wingdrive/blob/main/docs/releases/3.19.0.md).

[Choose an installer](/download/) or [see every change](/changelog/).
