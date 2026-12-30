//! # Second copies
//!
//! `core::ops::redundancy::protect` copies files that exist only once to another physical disk.
//! A preview plans the copies from the index, the action starts them only when the plan is still
//! the one that was shown, and a job makes one verified copy for each content.
//!
//! The job reuses the inner part of the copy job: the loop that writes a temporary file, flushes
//! it, reads it back and compares its full hash. It does not start a `FileCopyJob`, because that
//! job publishes with a rename that replaces what is there, gives up an interrupted batch with
//! receipts instead of continuing it, and knows nothing about disks, changed sources or the
//! index. Those five points are what makes a copy count.
//!
//! Nothing here decides that a file is protected. The job asks
//! [`CopyIndex`](super::copies::CopyIndex) after it indexed the copy, so the summary, the lists
//! and this job cannot disagree. `docs/core/redundancy.mdx` has the rules and their reasons.

pub mod action;
pub mod input;
pub mod job;
pub mod output;
mod plan;
pub mod query;
mod store;
mod target;

pub use action::ProtectAction;
pub use input::{
	ProtectInput, ProtectPreviewInput, ProtectRunsInput, ProtectSelection, ProtectTargetsInput,
};
pub use job::RedundancyProtectJob;
pub use output::*;
pub use query::{ProtectPreviewQuery, ProtectRunsQuery, ProtectTargetsQuery};

/// Start of the name of a copy that is not verified yet. No scan indexes such a file.
pub const PARTIAL_PREFIX: &str = ".wing-protect-";
