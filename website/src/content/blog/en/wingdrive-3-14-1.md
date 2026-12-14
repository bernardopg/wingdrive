---
title: "WingDrive 3.14.1 resumes interrupted OneDrive uploads"
description: "Uploads continue from the last confirmed byte, and the transfer view shows progress for large files on Google Drive and OneDrive."
date: "2026-12-11"
category: releases
---

Imagine sending a large video and losing your connection near the end. In version 3.14.1, WingDrive checks how much OneDrive has received and continues from the next byte. Uploading in chunks also lets you send files larger than available memory.

## Following a transfer

Open the job list during a copy. The percentage, speed and estimated time remaining follow the bytes transferred, even with a single file in the queue. If the connection drops, the indicators hold steady until the transfer continues.

Byte progress covers uploads and downloads on Google Drive and OneDrive. The upload recovery described here applies to OneDrive.

[Download version 3.14.1 and read the full release notes](https://github.com/bernardopg/wingdrive/releases/tag/v3.14.1).
