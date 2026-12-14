---
id: INTG-022
title: "Separate OneDrive and SharePoint identities"
status: To Do
assignee: bernardopg
parent: INTG-000
priority: Medium
milestone: M8
sprint: S16
tags: [integrations, onedrive, microsoft, oauth, partial]
last_updated: 2026-12-14
related_tasks: [INTG-020, INTG-010]
whitepaper: Section 4.10
depends_on: [INTG-020]
---

## Outcome

Audit existing Graph support. Scope tokens, drive IDs and delta cursors by account, site and document library.

Prerequisites: [INTG-020](../core/INTG-020-integration-provider-framework.md).

Resume from the evidence below. This work was partially complete in S06 and is queued for review. Recheck the remaining items on the current build.

## Acceptance test

- [ ] Test personal and organizational fixtures with overlapping paths. Revoke one site and confirm the other remains accessible.

## Engineering notes and existing criteria

## Description

Microsoft identity platform supports public desktop clients with PKCE and loopback redirects. Microsoft Graph covers personal OneDrive, OneDrive for Business and SharePoint document libraries, with delta queries and resumable upload sessions.

## Implementation Steps

1. Register an app in Microsoft Entra (personal and work accounts), public client, loopback redirect.
2. Scopes `Files.ReadWrite.All`, `offline_access`, `User.Read`; work tenants may need admin consent.
3. Backend over Graph: drive items, `@microsoft.graph.downloadUrl`, upload sessions, `quickXorHash` as revision, recycle bin.
4. Delta queries for change detection.
5. Publisher verification in Entra to avoid the unverified-publisher warning.

## Progress (2026-11-13)

Done in code with INTG-010: sign-in as a public client with PKCE through the shared loopback
listener (`http://localhost:<port>/oauth/callback`), scopes `Files.ReadWrite`, `User.Read`,
`offline_access`, both connection modes, OneDrive mounted as `onedrive://<email>/` with a sidebar
location, rotated refresh tokens saved back to the library, CLI `wing integrations connect onedrive`
and `microsoft-client`, and `core/tests/microsoft_integration_test.rs` against a fake identity
platform. File operations go through OpenDAL's OneDrive service with an access token only.

Left: register WingDrive's app in Microsoft Entra and pass `WINGDRIVE_MICROSOFT_CLIENT_ID` to
release builds (as INTG-001 does for Google), a round trip against the real OneDrive, SharePoint
libraries and "Shared with me", delta queries, and publisher verification.

> 2026-11-22 (DEV-008): moved to `To Do` during S05 board cleanup. Blocked on third party: Microsoft
> Entra app registration, publisher verification, and real OneDrive/SharePoint validation; not
> actively in progress.

## Progress (2026-12-08)

- WingDrive's app registration exists in Microsoft Entra: "WingDrive", application (client) ID
  `1d0188c4-1c41-4f93-aa82-db8e0c445a90`, personal and work or school accounts, public client,
  redirect `http://localhost/oauth/callback`, delegated Graph scopes `openid`, `profile`, `email`,
  `offline_access`, `User.Read`, `Files.ReadWrite`, privacy and terms URLs on wingdrive.org.
  The repository secret `WINGDRIVE_MICROSOFT_CLIENT_ID` holds the ID, so the next release ships
  it (`release.yml`, `windows-bundle.yml`, `macos-bundle.yml` already pass it).
- Real round trip with a personal account, CLI against a daemon built from this branch: list the
  root and nested folders, create folders in the root and with accents, upload a text file and a
  30 MB file, download both (SHA-256 equal), rename, move to the recycle bin, and a two-way cloud
  sync pair (local add, remote add, local edit, local delete propagated, remote edit of the same
  size).
- Three OpenDAL bugs found on the way, fixed by calling Graph directly in `OneDriveBackend`:
  listing failed on every personal OneDrive root ("data did not match any variant of untagged
  enum ItemType", the Personal Vault has only a `remoteItem` facet; OneNote `package` items
  break it too), and creating a folder in the drive root sent `root:/children` (400), which also
  failed every copy into a new top-level folder, and deleting a folder listed it first and failed
  like the root listing. Covered by a fake Graph test.

Left:

- Check the Settings > Integrations sign-in in a release build that carries the client ID.
- Publisher verification: the consent page says "unverified". It needs a Microsoft Partner
  Network ID tied to a verified domain.
- SharePoint libraries and "Shared with me": the account used has no Microsoft 365 business
  tenant, so they cannot be tested for real without a paid or developer tenant. They need
  `Sites.Read.All` / `Files.ReadWrite.All`, which work and school tenants may gate on admin
  consent.
- Delta queries for change detection.

## Acceptance Criteria

- [ ] Users connect the service from Settings > Integrations with no developer setup.
- [x] Browse, upload, download, rename, trash and cloud sync work against the real service.
- [x] Several accounts per library.
- [x] Docs in `docs/core/integrations.mdx`; website still to do.

## Sprint (2026-12-02)

Carried over from S05, which ended on 2026-11-25, to S06.
