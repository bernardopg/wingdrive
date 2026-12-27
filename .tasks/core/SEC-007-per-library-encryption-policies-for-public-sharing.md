---
id: SEC-007
title: "Declare which protected libraries may share content"
status: Done
assignee: bernardopg
parent: SEC-000
priority: High
tags: [security, encryption, sharing, policies]
whitepaper: Section 7.10
milestone: M7
sprint: S15
last_updated: 2026-12-27
depends_on: [SEC-002]
---

## Outcome

Keep sharing disabled until the library owner selects a policy. Separate encrypted storage from access to an unlocked session.

Prerequisites: [SEC-002](../core/SEC-002-database-encryption.md).

## Acceptance test

- [x] Lock during an active read and restart the daemon. New requests must be denied and no secret or plaintext preview may persist in logs.

## Engineering notes and existing criteria

## Description

Implement per-library encryption policies to enable secure public sharing of files. This will allow users to create libraries with different levels of security, depending on their needs.

## Implementation Steps

1.  Design a system for defining and managing encryption policies for each library.
2.  Implement the logic to enforce the encryption policy for all files in a library.
3.  For publicly shared libraries, use a well-known public key for encryption.
4.  For private libraries, use a user-specific key for encryption.

## Acceptance Criteria

- [x] A user can create a library with a specific encryption policy.
- [x] The encryption policy is enforced for all files in the library.
- Rejected: "Files in a publicly shared library can be decrypted by anyone with the public key". A key that everyone knows protects nothing and would only make public content look encrypted.
- [x] Files in a private library can only be decrypted by the owner.

## Evidence (2026-12-26)

Merged in #820 at 5296797d6. Checked at 42d8f523b on Linux (Ubuntu 24.04).

Each library has a sharing policy: `off`, `paired_devices` or `unrestricted`. One gate (`core/src/library/sharing.rs`) answers for every route that sends content elsewhere. A library with a password shares nothing until its owner chooses. `libraries.lock` closes an open protected library. The list of routes is in `docs/core/library.mdx`, "Sharing Policy".

| Item | Proof |
|---|---|
| Sharing stays off until a policy is chosen | `cargo test -p wing-core --test library_sharing_test -- --test-threads=1` (11 passed) |
| Lock during an active read, and restart: new requests are denied | `cargo test -p wing-core --test library_lock_test -- --test-threads=1` with a real `wing-daemon`, ended with SIGTERM and with SIGKILL |
| No secret and no plaintext preview in logs | The same suite reads every file below the home, data and temporary folders. No match for the password, file content, file name, tag or search query |
| Previews of a locked library | `cargo test -p wing-server --test server_process previews`: 423 during a download, after the lock and after a restart. `main` answered 200 |
| A policy per library, enforced for its files | The suites above. Original files and `sidecars/` are not encrypted, as documented |
| Only the owner opens a private library | `library_encryption_test` of SEC-002 |

All 15 new tests fail on `main`.

After the update a library that already has a password stops sharing and syncing until its owner chooses a policy. The unlock dialog, `wing library open`, the settings page and each refusal say so.

Limits: `sidecars/` stays readable on disk. The policy does not sync between devices. Windows, macOS, phones, a packaged desktop window, a real cloud account and two physical devices were not tested. Two older gaps on the receiving side are in [SEC-012](SEC-012-limit-what-a-paired-device-can-ask-for.md), and wrong texts of the command line and the docs in [CLI-012](CLI-012-tell-the-truth-about-protected-libraries-in-the-command-line-and-the-docs.md).

Checked on 2026-12-27 with 3.19.0: a protected library was created, backed up and restored on a second computer. The backup holds no readable name, a wrong password leaves nothing behind, and the search finds the files after the right one. Between two computers and an Android phone, the policy `off` let nothing through, and `paired-devices` caught up. Still open: iOS, macOS and a real cloud account.
