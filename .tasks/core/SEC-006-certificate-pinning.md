---
id: SEC-006
title: "Plan certificate rotation and recovery for managed endpoints"
status: To Do
assignee: bernardopg
parent: SEC-000
priority: Medium
tags: [security, networking, certificate-pinning]
whitepaper: Section 7.5
milestone: M7
sprint: S15
last_updated: 2026-12-14
---

## Outcome

Identify which endpoints the project controls and document trust bootstrap and rotation before adding pins.

## Acceptance test

- [ ] Test a current certificate, overlapping replacement, expiry and an unrelated issuer on a local fixture. Do not weaken default TLS verification.

## Engineering notes and existing criteria

## Description

Implement certificate pinning for all connections to third-party cloud storage providers. This will protect against man-in-the-middle attacks by ensuring that the application only connects to trusted servers.

## Implementation Steps

1.  Integrate a library for certificate pinning into the networking stack.
2.  Obtain the public key fingerprints of the trusted cloud storage providers.
3.  Configure the networking stack to only allow connections to servers with a matching public key fingerprint.
4.  Implement a mechanism for updating the pinned certificates.

## Acceptance Criteria

- [ ] The application rejects connections to servers with untrusted certificates.
- [ ] The application can successfully connect to trusted cloud storage providers.
- [ ] The list of pinned certificates can be updated without requiring a full application update.
