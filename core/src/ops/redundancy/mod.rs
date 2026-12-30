//! Redundancy awareness operations
//!
//! Provides queries for understanding data redundancy across physical disks:
//! - `copies`: what counts as an independent copy, for the summary and the search filters
//! - Summary statistics (bytes and files of each volume by redundancy status)
//! - `protect`: a verified second copy of the files that only one disk holds

pub mod copies;
pub mod protect;
pub mod summary;
