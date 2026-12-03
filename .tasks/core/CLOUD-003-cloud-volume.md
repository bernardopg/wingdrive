---
id: CLOUD-003
title: Cloud Storage Provider as a Volume
status: Done
assignee: bernardopg
parent: CLOUD-000
priority: High
milestone: M5
sprint: S09
tags: [cloud, storage, volume, s3, upstream-backlog]
whitepaper: Section 5.2
last_updated: 2026-12-02
---

## Description

Implement support for a cloud storage provider (e.g., S3-compatible service) as a native WingDrive Volume. This will allow users to add cloud storage as a location in their library, just like a local disk.

## Implementation Steps

1.  Create a new `Volume` implementation for a generic S3-compatible API.
    - `VolumeBackend` trait implemented
    - `CloudBackend` with OpenDAL integration for S3-compatible services
    - Support for S3, R2, MinIO, Wasabi, Backblaze B2, DigitalOcean Spaces
2.  Implement the necessary file operations (read, write, list, delete) for the S3 API.
    - `read()`, `read_range()`, `write()`, `read_dir()`, `metadata()`, `exists()`
    - Sample-based content hashing using ranged reads (~58KB for large files)
3.  Integrate the new cloud volume type into the `VolumeManager`.
    - Cloud volumes tracked in database
    - Credentials encrypted with XChaCha20-Poly1305 and stored in OS keyring
    - `VolumeAddCloudAction` and `VolumeRemoveCloudAction` implemented
4.  Develop the CLI/UI flow for adding and configuring a cloud storage volume.
    - CLI commands: `wing volume add-cloud`, `wing volume remove-cloud`
    - Support for custom endpoints (R2, MinIO, etc.)
5.  Update query system to support cloud paths.
    - `Entry::try_from` supports `WingPath::Cloud`
    - `DirectoryListingQuery` supports cloud directories
    - `FileByPathQuery` supports cloud files
6.  Update indexer to use VolumeBackend for I/O operations.
    - Query layer supports cloud paths
    - Discovery phase uses backend.read_dir()
    - Processing phase handles cloud backends (skips change detection for cloud)
    - Content phase uses backend for content hashing

## Acceptance Criteria

- [x] A user can add an S3 bucket as a new location in their library.
- [x] Files can be copied to and from the cloud volume.
- [x] The cloud volume can be indexed like any other location.

## Implementation Files

**Core Backend:**

- `core/src/volume/backend/mod.rs` - VolumeBackend trait
- `core/src/volume/backend/local.rs` - LocalBackend implementation
- `core/src/volume/backend/cloud.rs` - CloudBackend with OpenDAL

**Credential Management:**

- `core/src/crypto/cloud_credentials.rs` - CloudCredentialManager

**Actions:**

- `core/src/ops/volumes/add_cloud/` - VolumeAddCloudAction
- `core/src/ops/volumes/remove_cloud/` - VolumeRemoveCloudAction

**CLI:**

- `apps/cli/src/domains/volume/` - CLI commands

**Query System:**

- `core/src/domain/entry.rs` - Cloud path support
- `core/src/ops/files/query/directory_listing.rs` - Cloud directory browsing
- `core/src/ops/files/query/file_by_path.rs` - Cloud file lookup

## Next Steps

1. Test end-to-end cloud volume indexing with MinIO or real S3
2. Implement file copy operations for cloud volumes
3. Add OAuth support for Dropbox and OneDrive (Google Drive done in CLOUD-004)

## WingDrive triage (2026-10-16)

Inherited from upstream Spacedrive. It is not on WingDrive's desktop file-manager path, so it
is parked in the Later milestone M5 (`.tasks/ROADMAP.md`). Re-decide whether WingDrive wants it
before pulling it into a sprint.

## Closed (2026-12-02)

Every acceptance criterion was checked on 2026-11-12. The next steps it listed landed elsewhere:
copy to and from cloud volumes in FILE-003 and CLOUD-004 (3.2.0), Google Drive in CLOUD-004, and
OneDrive and Dropbox sign-in in the integrations epic (INTG-022, INTG-021). An end-to-end run
against MinIO or real S3 was not recorded; INTG-030 covers object storage from the UI.
