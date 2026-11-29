---
id: FSYNC-003
title: FileSyncService Core Implementation
status: Done
assignee: bernardopg
parent: FSYNC-000
priority: High
tags: [service, core, orchestration, resolver, upstream-backlog]
design_doc: workbench/FILE_SYNC_IMPLEMENTATION_PLAN.md
last_updated: 2026-11-28
related_tasks: [FSYNC-001, FSYNC-002, INDEX-010, INDEX-011, FILE-006]
milestone: M4
sprint: S07
---

## Description

Implement the core FileSyncService - a service-based orchestrator that calculates sync operations from index queries and dispatches FileCopyJob and DeleteJob to perform work.

**Architecture:** Service dispatches jobs, doesn't execute operations directly. This enables proper separation of concerns and reuses battle-tested file operation infrastructure.

**Dependencies:** Requires INDEX-010 (bidirectional UUID reconciliation) for unified identity across ephemeral and persistent indexes, and INDEX-011 (rules-free scan mode) for complete filesystem coverage. The resolver's diff logic is shared with FILE-006 (path intersection).

## Service Structure

```rust
// Location: core/src/service/file_sync/mod.rs

pub struct FileSyncService {
    db: Arc<DatabaseConnection>,
    job_manager: Arc<JobManager>,
    context: Arc<CoreContext>,
    conduit_manager: Arc<ConduitManager>,
    resolver: Arc<SyncResolver>,
    active_syncs: Arc<RwLock<HashMap<i32, SyncOperation>>>,
}
```

**Key Components:**

- **ConduitManager**: CRUD operations for sync conduits
- **SyncResolver**: Calculates operations from index queries
- **Active syncs tracker**: Prevents duplicate syncs, enables progress monitoring

## Implementation Steps

### 1. Create Service Module Structure

```
core/src/service/file_sync/
  ├── mod.rs           - FileSyncService main implementation
  ├── conduit.rs       - ConduitManager (CRUD operations)
  ├── resolver.rs      - SyncResolver (index queries & diff calculation)
  ├── conflict.rs      - ConflictResolver (bidirectional mode)
  └── history.rs       - Generation history queries
```

### 2. Implement ConduitManager

```rust
// core/src/service/file_sync/conduit.rs

pub struct ConduitManager {
    db: Arc<DatabaseConnection>,
}

impl ConduitManager {
    pub async fn create_conduit(...) -> Result<sync_conduit::Model>
    pub async fn get_conduit(id: i32) -> Result<sync_conduit::Model>
    pub async fn list_enabled() -> Result<Vec<sync_conduit::Model>>
    pub async fn update_after_sync(conduit_id: i32) -> Result<()>
    pub async fn create_generation(...) -> Result<sync_generation::Model>
    pub async fn complete_generation(gen_id: i32) -> Result<()>
}
```

**Responsibilities:**

- Validate entries are directories before creating conduit
- Check for duplicate conduits
- Manage generation records
- Update statistics after successful sync

### 3. Implement SyncResolver

```rust
// core/src/service/file_sync/resolver.rs

pub struct SyncResolver {
    db: Arc<DatabaseConnection>,
}

impl SyncResolver {
    pub async fn calculate_operations(
        &self,
        conduit: &sync_conduit::Model,
    ) -> Result<SyncOperations>
}

pub struct SyncOperations {
    pub source_to_target: DirectionalOps,
    pub target_to_source: Option<DirectionalOps>, // Bidirectional only
    pub conflicts: Vec<SyncConflict>,
}

pub struct DirectionalOps {
    pub to_copy: Vec<EntryWithPath>,
    pub to_delete: Vec<EntryWithPath>,
}
```

**Index Query Logic:**

1. Load entries recursively for both source and target
2. Build path maps (relative path → entry)
3. Apply mode-specific resolution:
   - **Mirror**: source_only → copy, target_only → delete
   - **Bidirectional**: detect changes since last sync, find conflicts
   - **Selective**: (future) access pattern filtering

**Key Method:**

```rust
fn resolve_mirror(
    source_map: &HashMap<PathBuf, entry::Model>,
    target_map: &HashMap<PathBuf, entry::Model>,
) -> Result<SyncOperations> {
    // Files in source but not target → copy
    // Files differ (content_id mismatch) → copy
    // Files in target but not source → delete
}
```

### 4. Implement FileSyncService Core

```rust
// core/src/service/file_sync/mod.rs

impl FileSyncService {
    pub async fn sync_now(&self, conduit_id: i32) -> Result<SyncHandle> {
        // 1. Load conduit and verify enabled
        // 2. Check if already syncing
        // 3. Verify library sync is complete
        // 4. Calculate operations via resolver
        // 5. Create new generation
        // 6. Dispatch job batches (copy + delete)
        // 7. Track active sync
        // 8. Start monitoring background task
        // 9. Return handle
    }

    async fn dispatch_job_batch(
        &self,
        conduit: &sync_conduit::Model,
        operations: &DirectionalOps,
        direction: &str,
    ) -> Result<JobBatch> {
        // Dispatch FileCopyJob if to_copy is not empty
        // Dispatch DeleteJob if to_delete is not empty
        // Return JobBatch with job IDs
    }

    async fn monitor_sync_internal(...) -> Result<()> {
        // Phase 1: Wait for copy jobs to complete
        // Phase 2: Wait for delete jobs to complete (after copies)
        // Phase 3: Mark sync as complete
        // Phase 4: Start verification (Trust Watcher approach)
        // Phase 5: Remove from active syncs
    }
}
```

**Job Ordering Critical Rule:**
Copies must complete before deletes to prevent data loss.

### 5. Implement Conflict Resolution

```rust
// core/src/service/file_sync/conflict.rs

pub struct ConflictResolver {
    strategy: ConflictStrategy,
}

pub enum ConflictStrategy {
    NewestWins,           // Use most recent modification
    SourceWins,           // Source always wins
    TargetWins,           // Target always wins
    CreateConflictFile,   // Create "file (conflict).txt"
    PromptUser,           // UI intervention required
}
```

## Files to Create

**Core Service:**

- `core/src/service/file_sync/mod.rs` - Main service implementation
- `core/src/service/file_sync/conduit.rs` - ConduitManager
- `core/src/service/file_sync/resolver.rs` - SyncResolver
- `core/src/service/file_sync/conflict.rs` - ConflictResolver
- `core/src/service/file_sync/history.rs` - Generation history queries

## Acceptance Criteria

- [x] FileSyncService struct with ConduitManager and SyncResolver (`core/src/service/file_sync/mod.rs`)
- [x] ConduitManager implements full CRUD for conduits (`create_conduit`, `get_conduit`, `list_all`, `update_conduit`, `set_enabled`, `delete_conduit`; `conduit_settings_can_change_after_creation`)
- [x] SyncResolver calculates operations from index queries (`test_sync_resolver_calculates_operations`)
- [x] Mirror mode sync works end-to-end (MVP) (`mirror_sync_makes_the_target_match_the_source` on two indexed locations)
- [x] sync_now() creates generation and dispatches jobs (`FileSyncService::sync_now`)
- [x] Job ordering enforced: copies complete before deletes (`a_failed_copy_stops_the_sync_before_any_deletion`)
- [x] Active sync tracking prevents duplicate syncs (`active_syncs`, `is_syncing`)
- [x] Monitor task waits for jobs and updates state (`finish_sync` waits each `JobHandle`, records stats, errors and the verification status)
- [x] Library sync verification prevents operation when index stale (`Endpoint::ensure_ready`: location on this device with a completed scan; `sync_waits_for_the_index_and_refuses_other_devices`)
- [x] Trust Watcher verification flow implemented (after the jobs the written folder is indexed again and the plan recomputed; it must be empty for `verified`)
- [x] Integration test: Mirror sync copies files source → target (`mirror_sync_makes_the_target_match_the_source`, `test_mirror_sync_with_files`)
- [x] Integration test: Mirror sync deletes extraneous files from target (`mirror_sync_makes_the_target_match_the_source`, `test_sync_resolver_calculates_operations`)
- [x] Integration test: Cannot start sync when library sync incomplete (`sync_waits_for_the_index_and_refuses_other_devices`: scanning, failed scan, other device)

## Verification Flow (Trust Watcher)

```rust
async fn complete_sync_with_verification(...) -> Result<()> {
    // 1. Mark sync as complete
    // 2. Update status to "waiting_watcher"
    // 3. Trigger watcher scan on both endpoints
    // 4. Wait for watcher completion
    // 5. Update status to "waiting_library_sync"
    // 6. Wait for library sync round
    // 7. Re-run sync resolution
    // 8. If no operations needed → "verified"
    // 9. If operations still needed → "failed:<reason>", optionally retry
}
```

**Why Trust Watcher?**

- Single source of truth: Watcher maintains index consistency
- No duplication: Sync doesn't need filesystem semantics
- Handles concurrent changes: User modifications during sync detected naturally
- Eventual consistency: System converges over multiple sync rounds

## Performance Considerations

**Index Queries:**

- Use location_id filtering for efficient entry queries
- Implement pagination for very large directories
- Cache path maps during resolution

**Job Batching:**

- Parallel copy jobs (configurable via parallel_transfers setting)
- Sequential deletes after all copies complete
- Progress aggregation from job manager

## Architectural Update: Unified Index Layer

The original design assumed the SyncResolver queries the persistent index exclusively. This has a gap: files excluded by indexer rules (node_modules, .git, gitignored files) are invisible to sync.

The updated approach uses the ephemeral index as a complete filesystem layer:

1. **INDEX-010**: Ensures ephemeral UUIDs match persistent UUIDs for already-indexed files
2. **INDEX-011**: Provides rules-free scan mode so sync can see every file on disk
3. **FILE-006**: Extracts the path diffing logic into a shared operation usable by both sync and smart copy

The SyncResolver should use the ephemeral cache (with complete scan) as its data source instead of querying the persistent DB directly. This gives it full filesystem visibility while still leveraging persistent content IDs and metadata where available.

## References

- Implementation: FILE_SYNC_IMPLEMENTATION_PLAN.md (Lines 637-1855)
- Resolver logic: Lines 1133-1430
- Verification: Lines 1699-1855
- Related: FSYNC-001 (DeleteStrategy), FSYNC-002 (entities), FILE-001 (FileCopyJob)
- Dependencies: INDEX-010, INDEX-011, FILE-006

## WingDrive triage (2026-10-16)

Inherited from upstream Spacedrive. It belongs to multi-device integration (M4 in
`.tasks/ROADMAP.md`), which starts only after M2 and M3. Re-check the design against current
WingDrive code before pulling it into a sprint.

## Progress (2026-11-22, S07 step 3)

- Added `FileSyncService::preview_sync()` and opened PR #490 for preview/step 2 support.
- S07 step 3 (recebimento temporário verificado antes de promover): `core/src/service/network/protocol/staged_receive.rs` already writes to a hidden sibling partial, fsyncs, and commits only after verification; `file_transfer.rs` verifies size and final blake3 hash before commit and removes partial on failure. `sweep()` removes abandoned partials from journal on next start.
- Added Windows-safe replacement in `staged_receive::commit()` (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH`) because `std::fs::rename` does not replace existing destination on Windows; this targets the S07 "substituição no Windows" criterion.
- Evidence present in code/tests: `staged_receive` tests (`commit_replaces_destination_and_clears_journal`, `sweep_removes_partials_a_killed_receive_left`), `file_transfer` tests including `test_push_replaces_longer_destination_without_stale_bytes`. Full Windows substitution still requires Windows CI/runtime validation.

## Realignment (2026-11-23)

- PR #490 merged with `preview_sync()` and Windows-safe staged receive replacement (`MoveFileExW` MOVEFILE_REPLACE_EXISTING|MOVEFILE_WRITE_THROUGH). S07 step 3 evidence needs Windows CI/runtime confirmation; step 4 CLI consulta/obtenção flow remains pending. Kept In Progress.

## Progress

- 2026-11-28: Mirror works end to end on real files. The resolver copies a missing folder whole and
  lists nothing below it, deletes only the topmost extra item, leaves a file/folder clash (and what is
  inside it) as a `TypeMismatch` conflict, and skips the `.wing-undo-*` stash folders on both sides.
  The service groups copies into one `FileCopyJob` per destination folder (before, every copy went to
  the first source path), waits for them, then runs one `DeleteJob`; a failed copy ends the sync with
  the error on the conduit and nothing deleted. The monitor no longer sleeps and assumes success: it
  waits for the jobs, records files, bytes and errors on the generation and the conduit totals, and
  verifies on disk (`verified` or `failed:<n> paths differ`). Two `sync_now` calls at once start one
  sync. Left: refuse a sync while the library sync is behind, and replace the disk check with the
  watcher-driven verification described above.
- 2026-11-28: the index checks and the index verification are in. Before planning, each folder must
  be in a location of this device with a finished scan; otherwise the sync is refused with the reason
  and the conduit stores it. After the jobs, the written folder is indexed again and, for mirror, the
  plan computed again: an empty plan plus the disk check gives `verified`. The watcher is not needed
  for this: the re-index is the same scan the watcher would trigger, run directly and awaited.
  `file_sync_mirror_e2e_test` now runs in CI. RPC, CLI and UI for conduits stay in FSYNC-004.
