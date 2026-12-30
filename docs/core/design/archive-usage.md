# Archive System

Archive is WingDrive's data archival system for indexing external data sources beyond the filesystem. While the VDFS manages files, Archive handles everything else: emails, notes, messages, bookmarks, calendar events, contacts, and more.

## Features

- **Universal Indexing** - Adapters ingest data from Gmail, Slack, Obsidian, Chrome, Safari, GitHub, Apple Notes, Calendar, Contacts, and more via a script-based protocol
- **Hybrid Search** - Combines full-text search (SQLite FTS5) with semantic vector search (LanceDB + FastEmbed) merged via Reciprocal Rank Fusion
- **Safety Screening** - Waits for a classifier. The verdicts, the filter in the search and the mark in lists work, but a stub finds every text safe, so nothing is quarantined today. See [Safety & Trust](#safety--trust)
- **Schema-Driven Sources** - Each data source is self-contained with its own SQLite database, vector index, and TOML schema
- **AI-Ready** - Planned: Wingbot queries archived data through structured search APIs with built-in safety metadata. No assistant reads sources today
- **P2P Sync** - Source metadata syncs across devices via library sync

## Quick Start

### 1. Create a Source

```typescript
// Create a Gmail source
const source = await core.sources.create({
  name: "Work Gmail",
  adapter_id: "gmail",
  trust_tier: "external",
  config: {
    email: "work@example.com",
    // OAuth flow happens automatically
  }
});
```

### 2. Sync Data

```typescript
// Trigger sync job
const jobId = await core.sources.sync({
  source_id: source.id
});

// Monitor progress
core.jobs.subscribe(jobId, (progress) => {
  console.log(`Synced ${progress.current}/${progress.total} items`);
});
```

### 3. Search

```typescript
// Hybrid search across all sources
const results = await core.sources.search({
  query: "budget proposal Q4",
  source_ids: [source.id],
  limit: 20
});

// Results include both FTS and vector matches
results.forEach(result => {
  console.log(`${result.title} (score: ${result.score})`);
  // Always false until the safety screening has a classifier.
  console.log(`Flagged: ${result.flagged}`);
});
```

## Architecture

### Components

```
┌─────────────────────────────────────────────────────────┐
│                    WingDrive Library                    │
├─────────────────────────────────────────────────────────┤
│  VDFS (Files)              Archive (Everything Else)    │
│  ├─ Locations              ├─ Sources                   │
│  ├─ Entries                │  ├─ Gmail                  │
│  ├─ Content IDs            │  ├─ Slack                  │
│  └─ Sidecars               │  ├─ Obsidian               │
│                            │  └─ Chrome History         │
│                            │                             │
│                            ├─ Hybrid Search              │
│                            │  ├─ FTS5 (keywords)         │
│                            │  └─ LanceDB (semantic)      │
│                            │                             │
│                            └─ Safety Pipeline            │
│                               ├─ Classifier (planned)    │
│                               ├─ Trust Tiers             │
│                               └─ Quarantine (empty)      │
└─────────────────────────────────────────────────────────┘
```

### Storage Layout

Each library contains a `sources/` directory alongside the VDFS:

```
.winglibrary/
├─ library.db              # VDFS + source metadata
├─ sidecars/               # VDFS sidecars
└─ sources/                # Archive sources
   ├─ registry.db          # Optional separate registry
   └─ {source-uuid}/
      ├─ data.db           # Generated from TOML schema
      ├─ embeddings.lance/ # Vector index
      ├─ schema.toml       # Data type definition
      ├─ state/            # Adapter cursor state
      └─ cache/            # Adapter-specific caches
```

## Adapters

Adapters are processes that speak JSON lines on stdin and stdout. The contract is
`docs/core/adapters.mdx`, and `docs/core/adapter-store.mdx` describes how the store installs them.

They live in the registry repository
[`bernardopg/wingdrive-adapters`](https://github.com/bernardopg/wingdrive-adapters), not here:
`adapters/` holds the published ones (Obsidian, GitHub), `drafts/` the unfinished prototypes that
used to live in this repository (Gmail, Slack, Chrome and Safari history, Apple Notes, Calendar
and Contacts, OpenCode), and `templates/python/` a complete adapter to start from. Its README
explains how to check one with `wing adapter test`.

## Operations

### Sources

```typescript
// Create
core.sources.create(input: CreateSourceInput): SourceInfo

// List
core.sources.list(): SourceInfo[]

// Get
core.sources.get(id: Uuid): SourceInfo

// Update
core.sources.update(id: Uuid, updates: SourceUpdates): SourceInfo

// Delete
core.sources.delete(id: Uuid): void

// Sync
core.sources.sync(id: Uuid): JobId

// Sync all
core.sources.sync_all(): JobId[]

// Search
core.sources.search(query: SearchInput): SearchResult[]
```

### Records

```typescript
// List records in a source
core.sources.records.list(source_id: Uuid, limit?: number): Record[]

// Get specific record
core.sources.records.get(source_id: Uuid, record_id: string): Record

// Delete record
core.sources.delete_record(source_id: Uuid, record_id: string): void
```

### Quarantine

Planned. Neither operation exists yet.

```typescript
// List quarantined records
core.sources.quarantine.list(source_id: Uuid): QuarantinedRecord[]

// Release from quarantine
core.sources.release_quarantined(source_id: Uuid, record_id: string): void
```

### Adapters

```typescript
// List available adapters
core.sources.adapters.list(): AdapterInfo[]

// Get adapter details
core.sources.adapters.get(id: string): AdapterInfo

// List schemas
core.sources.schemas.list(): SchemaInfo[]
```

## Safety & Trust

The safety screening has no classifier yet. A stub finds every text safe, so no record is flagged or quarantined today. [Safety Screening of Sources](../../design/safety-screening.md) compares the choices. The parts below that work wait for one of them.

### Trust Tiers

Sources are assigned trust tiers that determine screening strictness:

- **authored** - Content you created (Obsidian notes, drafts)
- **collaborative** - Shared workspaces (Slack channels, shared docs)
- **external** - Public or untrusted sources (Gmail, GitHub issues)

### Safety Pipeline

```
Adapter Sync
    ↓
Screening (a stub today: every text is safe)
    ├─ Safe → Continue
    ├─ Flagged → Continue, with a warning in the search
    └─ Quarantined → Kept out of the search
    ↓
Classification (planned)
    ↓
Embedding (FastEmbed)
    ↓
Searchable
```

### Quarantine

No record is quarantined today. These parts work and wait for a classifier:
- A quarantined record is left out of the search
- It stays in the source's list, with a mark there and in the open item

These parts are planned:
- A view of everything in quarantine
- Releasing or deleting a record by hand
- Leaving quarantined records out of what an AI agent reads

## Development

### Running Tests

```bash
# Test the archive crate
cargo test -p wing-archive

# Test core integration
cargo test -p wing-core -- sources::

# Test an adapter against its fixtures/<case> folders
wing adapter test path/to/adapter
```

### Adding a Job

Jobs live in `core/src/ops/sources/` alongside their operations:

```rust
// core/src/ops/sources/my_job.rs
use crate::infra::job::prelude::*;

#[derive(Debug, Serialize, Deserialize)]
pub struct MyJob {
    pub source_id: Uuid,
}

impl Job for MyJob {
    const NAME: &'static str = "my_job";
    const RESUMABLE: bool = true;
}

#[async_trait]
impl JobHandler for MyJob {
    type Output = MyJobOutput;

    async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
        // Get source manager
        let mgr = ctx.library.source_manager()
            .ok_or_else(|| JobError::Internal("Source manager not initialized".into()))?;

        // Do work with progress reporting
        ctx.report_progress(MyProgress { current: 10, total: 100 }).await?;

        // Return output
        Ok(MyJobOutput { ... })
    }
}
```

### Debugging

Enable verbose logging:

```bash
RUST_LOG=wing_archive=debug,wing_core::data=debug cargo run
```

View source database:

```bash
sqlite3 ~/.winglibrary/MyLibrary/sources/{source-uuid}/data.db
.schema
SELECT * FROM records LIMIT 10;
```

Inspect vector index:

```python
import lancedb
db = lancedb.connect("~/.winglibrary/MyLibrary/sources/{source-uuid}/embeddings.lance")
table = db.open_table("embeddings")
print(table.schema)
```

## FAQ

**Q: How is this different from the VDFS?**

A: VDFS manages files on disk with content identity and cross-device awareness. Archive manages structured data from external sources (emails, notes, etc.) that aren't files.

**Q: Do adapters run in a sandbox?**

A: Adapters run as subprocess with limited privileges. They receive config via stdin and emit records via stdout. No filesystem or network access unless explicitly granted.

**Q: Can I sync the same source to multiple devices?**

A: Yes. Source metadata syncs via library sync. Each device can independently sync data from the source, or you can configure one device to sync and distribute snapshots.

**Q: What happens if an adapter crashes?**

A: The sync job tracks progress via cursor state. Resume from the last successful checkpoint. Partial syncs don't corrupt the database.

**Q: Can I search across both files and sources?**

A: Not yet. Currently file search and source search are separate. Unified federated search is planned for a future release.

**Q: How do I handle OAuth secrets?**

A: Secrets are stored encrypted in WingDrive's KeyManager (OS keychain + redb). Adapters receive decrypted secrets as environment variables during sync.

**Q: What's the performance impact?**

A: Archive runs as background jobs. Embeddings are generated incrementally. Search is fast (FTS5 + LanceDB are both optimized for low-latency queries). Typical overhead: <5% CPU during sync, <100MB RAM per source.

## Contributing

See [CONTRIBUTING.md](../../CONTRIBUTING.md) for general guidelines.

For adapter contributions, see [ADAPTERS.md](../ADAPTERS.md).

## License

Apache-2.0 - See [LICENSE](../../LICENSE) for details.
