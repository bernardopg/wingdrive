---
id: DEV-010
title: "Update what the cooldown held back"
status: To Do
assignee: bernardopg
parent: DEV-000
priority: Low
milestone: M3
sprint: S09
tags: [dependencies, ci, docs]
last_updated: 2026-12-26
---

## Description

The bumps of 2026-12-26 (#818, #829) left out versions that were younger than the cooldown of `.github/dependabot.yml`, and one that Cargo refuses.

| Item | Version | Free on |
|---|---|---|
| Rust toolchain | 1.101.0 | 2026-12-31 |
| jsonschema | 0.67 | 2027-01-03 |
| three and `@types/three` | 0.188 | 2027-01-04 |
| sevenz-rust2 | 0.30 | 2027-01-05 |
| tauri-winrt-notification | 0.9 | 2027-01-06 |
| fontsource, three packages | 6.0 | 2027-01-08 |
| rusqlite | 0.44 | Blocked: `sqlx-sqlite` 0.9.1 needs an older `libsqlite3-sys` |
| openssl-sys | 0.9.119 | Moves to OpenSSL 4. Needs a build on every target |

Found on the way:

- ESLint 10 ignores `scripts/.eslintrc.cjs`, so the rules for `scripts` do not run
- `packages/wingdrive-primitives/src/__tests__/controls.test.tsx` waits 20 ms for an animation and failed once under load
- `CONTRIBUTING.md` and `docs/extensions/getting-started.mdx` ask for Rust 1.81+, and the workspace needs 1.89

TypeScript and `@babel/core` are now updated by hand, because the workspace holds each at two majors.

## Implementation Steps

- [ ] Update each item after its date, one commit per item, with the check that covers it
- [ ] Move the ESLint rules of `scripts` to a flat configuration
- [ ] Make the animation test wait for the value and not for a time
- [ ] Correct the Rust version in the docs

## Acceptance Criteria

- [ ] Each row is updated or has a written reason
- [ ] A wrong tag in `scripts` fails the lint
- [ ] The animation test passes 100 times under load
