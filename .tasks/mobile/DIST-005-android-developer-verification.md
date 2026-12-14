---
id: DIST-005
title: "Verify the Android package and developer identity"
status: To Do
assignee: bernardopg
parent: DIST-000
priority: Medium
milestone: M3
sprint: S14
tags: [android, distribution, signing, policy]
related_tasks: [DIST-001, DIST-006]
last_updated: 2026-12-14
whitepaper: Section 6.4
depends_on: [DIST-001]
---

## Outcome

Track account approval and app registration separately from build signing.

Prerequisites: [DIST-001](../mobile/DIST-001-google-play-account-signing-and-closed-test.md).

## Acceptance test

- [ ] Record non-secret confirmation for the exact package and signer. Test a supported install path and document any regional restriction.

## Engineering notes and existing criteria

## Description

Since 2026-09-30 certified Android devices in Brazil, Indonesia, Singapore and Thailand block apps
from unregistered developers installed from participating stores; Google extends it to every app,
sideloaded ones included, in 2027. Play registers apps it distributes, but the APKs on GitHub
Releases, Obtainium and F-Droid need the package name and every signing key registered. Without
it, users must use the "advanced flow" with a 24-hour wait.

## Implementation Steps

- [ ] In Play Console > Android developer verification, register `com.wingdrive.app`
- [ ] Add the SHA-256 fingerprint of the release key (same as the Play app signing key after DIST-001)
- [ ] If F-Droid signs with its own key (DIST-006), add the F-Droid key fingerprint, using `assets/adi-registration.properties` if the console asks for proof
- [ ] Recheck the global 2027 date on developer.android.com/developer-verification

## Acceptance Criteria

- [ ] The package name shows as registered with every key that signs a published APK
