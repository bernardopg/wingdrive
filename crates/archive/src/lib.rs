//! # wing-archive — WingDrive's Data Archival System
//!
//! A standalone crate for indexing external data sources beyond the filesystem.
//! Handles emails, notes, messages, bookmarks, calendar events, contacts, and more.
//!
//! ## Core capabilities:
//!
//! - **Universal indexing** — Adapters ingest data from external sources via a
//!   script-based protocol (stdin/stdout JSONL).
//!
//! - **Hybrid search** — Combines full-text search (SQLite FTS5) with semantic
//!   vector search (LanceDB + FastEmbed) merged via Reciprocal Rank Fusion.
//!
//! - **Safety screening** — A classifier reads the text of every record that the app can
//!   open, before it enters the search index. The classifier is still a stub that finds
//!   everything safe (see [`safety`]).
//!
//! - **Schema-driven sources** — Each data source has its own SQLite database,
//!   vector index, and TOML schema. Sources are portable.
//!
//! ## Architecture
//!
//! This crate is designed to be embedded in WingDrive's core. It does not include
//! the job system or operation layer — those live in `core/src/ops/sources/`.
//!
//! ```text
//! Core
//!   -> Library
//!     -> SourceManager (wraps wing-archive Engine)
//!       -> Engine
//!         -> AdapterRegistry
//!         -> SourceDb
//!         -> SearchRouter
//!         -> EmbeddingModel
//! ```

pub mod adapter;
pub mod db;
pub mod embed;
pub mod engine;
pub mod error;
pub mod harness;
mod network_folder;
pub mod registry;
pub mod related;
pub mod safety;
pub mod schema;
pub mod search;
pub mod source;
pub mod store;
pub mod writer;

// Re-export primary types at crate root
pub use adapter::script::ConfigField;
pub use adapter::{AdapterInfo, AdapterUpdateResult, SyncReport};
pub use engine::{Engine, EngineConfig};
pub use error::{Error, Result};
pub use registry::{DataTypeInfo, NewSource, Registry, SourceInfo, SyncPhase, SyncProgress};
pub use related::{RelatedGroup, RelationDirection};
pub use safety::{SafetyMode, SafetyPolicy, SafetyVerdict, Screener, TrustTier};
pub use schema::{DataTypeSchema, FieldType, ModelDef};
pub use search::{SearchFilter, SearchOutcome, SearchResult, SearchedSource};
