---
id: INTG-028
title: "Evaluate encrypted MEGA access"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Low
milestone: M8
sprint: S17
tags: [integrations, mega, encryption]
last_updated: 2026-12-14
related_tasks: [INTG-020]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Document client-side key handling and dependency licensing before implementing a read-only fixture.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

## Acceptance test

- [ ] Compare downloaded data against a known digest, reject a corrupt payload and confirm logout clears access to decrypted previews.

## Engineering notes and existing criteria

## Description

MEGA encrypts files client side. Its official SDK is C++ (BSD-2), so the connector needs bindings or a Rust implementation of the protocol, and keys never leave the device.

## Implementation Steps

1. Evaluate the C++ SDK through FFI against a Rust client.
2. Email, password and 2FA sign-in; store the session, never the password.
3. Backend with client-side encryption and decryption.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [ ] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [ ] Several accounts per library.
- [ ] Docs in `docs/core/integrations.mdx` and on the website.
