//! # Who may use a library
//!
//! Pairing proves which device is speaking. What it may do is a choice of the
//! owner, written down in signed records ([`record`]). [`ledger`] is the set of
//! records of one library, and [`decide`] says what a set means.
//!
//! The design is in `docs/design/library-access-and-shared-editing.md`.

pub mod decide;
pub mod ledger;
pub mod record;

pub use record::Role;
