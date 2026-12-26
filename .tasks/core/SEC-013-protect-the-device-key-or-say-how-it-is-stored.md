---
id: SEC-013
title: "Protect the device key, or say how it is stored"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: Medium
milestone: M7
sprint: S15
tags: [security, docs, crypto]
related_tasks: [SEC-007, SHARE-002]
last_updated: 2026-12-26
---

## Description

`docs/core/key-manager.mdx` says that the device key is in the keychain of the operating system and that the file `device_key` is for development only. The core always passes that file (`core/src/lib.rs`), so on every computer `secrets.redb` is protected by file permissions only. It holds cloud tokens, and since SHARE-002 also the password keys of public shares. Confirmed in the code on 2026-12-26.

The hint of the `unrestricted` sharing policy in the interface does not name public links yet (`unrestrictedHint`).

## Implementation Steps

- [ ] Decide with the owner: use the keychain where there is one, or keep the file and correct the docs. A server and a container have no keychain
- [ ] If the keychain is used, move an existing key without losing a secret, also when the keychain is locked
- [ ] Name public links in the hint, in every language, before SHARE-010 ships

## Acceptance Criteria

- [ ] The docs say where the key is on Linux, Windows, macOS, phones and in the container, and each one was looked at
- [ ] An upgrade keeps every stored token
- [ ] A computer without a keychain starts and says which protection it uses
