---
id: INTG-006
title: "Complete remote server sign-in"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, google, oauth, server, mobile]
last_updated: 2026-12-14
related_tasks: [INTG-001, MOB-000]
whitepaper: Section 4.10
depends_on: [INTG-001]
---

## Outcome

Define browser callback ownership for a client and server on different machines. Bind each request to its originating session.

Prerequisites: [INTG-001](../core/INTG-001-google-cloud-project-and-oauth-client-bundled-in-release-bui.md).

## Acceptance test

- [ ] Try simultaneous logins, an expired callback and user denial. Credentials must reach only the intended server profile.

## Engineering notes and existing criteria

## Description

The loopback redirect lands on `127.0.0.1` of the machine that runs the daemon. That works for the desktop app, but not when the web UI of a `wing-server` is opened from another computer, and not on Android or iOS where the core is embedded. Google's device code flow does not allow Drive scopes.

## Implementation Steps

1. wing-server: add a Web application OAuth client, an HTTPS `/oauth/google/callback` route on the server, and use it when the request did not come from loopback.
2. Android and iOS: use the platform client types with a custom URI scheme or app link and PKCE (AppAuth pattern), passing the code to the embedded core.
3. Share account storage and token refresh with the desktop path.

## Acceptance Criteria

- [ ] A user opening wing-server's web UI from a laptop connects Google Drive.
- [ ] The Android app connects a Google account.
