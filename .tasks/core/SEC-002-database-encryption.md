---
id: SEC-002
title: SQLCipher for At-Rest Library Encryption
status: In Progress
assignee: bernardopg
parent: SEC-000
priority: High
tags: [security, database, core, encryption, upstream-backlog]
whitepaper: Section 8.1
milestone: M5
sprint: S11
last_updated: 2026-12-13
---

## Description

Implement transparent, at-rest encryption for all library databases inside a `.winglibrary` directory using SQLCipher. Keys should be derived from a user-provided password using PBKDF2 to protect against brute-force attacks.

## Implementation Steps

1.  Integrate a `SQLCipher` compatible Rust crate (e.g., `sqlx-sqlcipher`).
2.  Modify the `Database::open` and `Database::create` methods to accept an optional password.
3.  Implement key derivation logic using `PBKDF2` with a unique, stored salt for each library.
4.  Develop the CLI/UI flow for prompting for and managing library passwords.

## Acceptance Criteria

- [x] A new library created with a password has its `library.db`, `jobs.db` and `sync.db` files encrypted.
- [x] The application can successfully connect to and query an encrypted database with the correct password.
- [x] An attempt to open an encrypted database without a password fails with a clear error.

## Evidence

[Linux verification and reproduction steps](../../docs/ci/library-encryption.md)
cover the daemon restart, terminal prompts, independent SQLite reader, password
checks and desktop dialog. The [library guide](../../docs/core/library.mdx)
explains how to unlock a library and what remains outside database encryption.
