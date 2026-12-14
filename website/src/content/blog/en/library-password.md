---
title: "What does a library password protect?"
description: "How we tested six SQLCipher databases on Linux and which files remain outside the scope of the password."
date: "2026-12-13"
category: engineering
---

When you create a protected library, WingDrive uses SQLCipher to store the local index, jobs and sync databases. Your original files stay in place with their existing system permissions.

## Two libraries, six databases

We created two temporary libraries with the same random password and wrote a marker in each. All six databases had different headers. Plain SQLite refused to open any of them.

After restarting the daemon, we tried to open the first library with a missing password and then a wrong password. Both attempts failed. With the right password the library returned the original identifier. We reopened the second library from the terminal with password input hidden.

## Where protection ends

Once you unlock a library, clients with access to the daemon can query it. The password covers local databases at rest. Original files, previews, exports, settings and remote replicas fall outside this test. Keep the password safe. This implementation has no lost password recovery.

[Read the test procedure and its limits](https://github.com/bernardopg/wingdrive/blob/87a1481/docs/ci/library-encryption.md).
