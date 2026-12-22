---
id: MOB-027
title: "Keep the test iPhone and Android phone controllable for QA"
status: To Do
assignee: bernardopg
parent: NET-008
priority: High
milestone: M10
sprint: S08
tags: [mobile, ios, android, testing, tooling]
last_updated: 2026-12-22
whitepaper: Section 6.4
---

## Outcome

An agent or a person can see and drive both phones from Linux when [NET-017](../core/NET-017-verify-wingdrop-in-twelve-directions-on-four-devices.md) runs, without a signature that expires unnoticed.

## Acceptance test

- [ ] From a cold start, follow the guide to capture the screen, tap, type and read the element tree on each phone.
- [x] The WebDriverAgent signature is refreshed without a cable once, before it expires, and the guide says how to see the remaining time.
- [x] The guide states which tool only shows the screen and which one controls it, and how to stop each one.

## Current state

On 2026-12-22 the iPhone initially rejected the runner. The USB reinstall restored the WebDriverAgent session.
A second install used only Tailscale and produced a profile expiring 2026-12-29 at 17:09 UTC. A new session opened
WingDrive and selected Network. The refresh job includes a pinned runner and checks every 30 minutes after login.
See the [device lab](../../.agents/skills/wingdrive-mobile-dev/references/device-lab.md) for the expiry check.
The full cold-start and typing test on both handsets remains open.

## Technical design

- Sign WebDriverAgent in the same way as the WingDrive test build and refresh both together.
- Keep device identifiers, addresses, unlock codes and account names out of the repository.
- Simulators remain the first choice for layout work. Physical phones are required for radio, background and share sheet tests.

## Implementation steps

- [x] Reinstall WebDriverAgent with the refreshable signature and record the expiry
- [ ] Document mirroring, control, screenshots and recording for both phones, and for the simulators
- [ ] Check the guide from a clean session

## Limits

Depends on the owner unlocking the phone and trusting the certificate. Account sign-in stays with the owner.
