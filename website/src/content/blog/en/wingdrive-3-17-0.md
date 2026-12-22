---
title: "WingDrive 3.17.0: find the original and keep the previous copy"
description: "Follow one poster from a folder search to a reviewed mirror, then send a single file to another computer with Wingdrop."
date: "2026-12-22"
category: releases
---

Which Aurora file should go to print? Our demo library has a JPEG preview, a PNG original, a PDF edition and a text note. A search in Posters finds just one of them. Switching to Library finds all four. Selecting Images leaves the JPEG and PNG side by side.

![A library search for Aurora filtered to images](/img/releases/317-search.webp)

Press Space to inspect a result and use the arrow keys to compare images. Save the search if you want tomorrow’s additions to appear. Put the final selection in a collection if you want to keep a specific set.

## A second copy you can check

Suppose your backup drive already has a different Aurora print. In Folder mirrors, check that the arrow points from the studio to the backup. Preview the plan and review the differing files before confirming. Extra files at the destination stay there by default.

The copy runs in the background. Check the completed generation before disconnecting the drive. Its receipt lets you restore the previous version, even after restarting WingDrive. Keep the recovery directory on the destination.

A schedule is useful for new work. If a batch would overwrite a file or encounters a file where it expects a folder, it waits for a manual decision. [See the exact commands and recovery checks](https://github.com/bernardopg/wingdrive/blob/v3.17.0/docs/releases/3.17.0.md).

## Send the proof, keep the library private

Use Wingdrop on a private local network for a one-off delivery. The recipient chooses a destination, shares a temporary invitation and checks the sender’s code. Neither computer joins the other’s library.

For devices you use every day, Android now scans pairing codes locally. We tested it on a Moto G7 running LineageOS without Google Play Services. The upgrade rehearsal preserved both test locations and 9,716 indexed files.

[Watch the desktop demonstration](/video/wingdrive-317-en.mp4) or [choose an installer](/download/).
