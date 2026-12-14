---
id: SHARE-011
title: "Link an optional registry account"
status: To Do
assignee: bernardopg
parent: SHARE-000
priority: Medium
tags: [sharing, cloud, accounts, auth]
milestone: M7
sprint: S15
last_updated: 2026-12-14
whitepaper: Section 5.6
depends_on: [SHARE-004]
---

## Outcome

Scope account credentials to the selected profile and define disconnect behavior before enabling publication.

Prerequisites: [SHARE-004](../core/SHARE-004-wingdrive-app-relay-configuration.md).

## Acceptance test

- [ ] Simulate consent rejection, refresh failure and unlink. Verify another profile cannot reuse tokens and private local access still works.

## Engineering notes and existing criteria

## Description

Link a desktop device to an wingdrive.app account so shares can be created, published, and managed from the web. v1 uses device-key-signed requests; the account binding is a lightweight `{account_id ↔ device_pubkey}` record on wingdrive.app.

## Implementation Steps

1. Desktop link flow: open browser to `wingdrive.app/link?code=…`; user signs in or signs up; wingdrive.app records `{device_pubkey → account_id}`
2. Per-device session token cached locally, encrypted via the existing keyring integration
3. Cloud client (`core/src/service/cloud/`) attaches the session token and signs requests with the device key
4. Unlink/sign-out clears local credentials and notifies wingdrive.app
5. Multiple devices per account supported; any linked device can publish or revoke shares the account owns

## Acceptance Criteria

- [ ] User can link a desktop device to an wingdrive.app account end-to-end
- [ ] Linked device can create and publish shares
- [ ] User can unlink without affecting other linked devices
- [ ] Compromised device sessions can be revoked from wingdrive.app; the desktop UI surfaces the linked-device list
