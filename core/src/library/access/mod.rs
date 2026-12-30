//! # Who may use a library
//!
//! Pairing proves which device is speaking. What it may do is a choice of the
//! owner, written down in signed records ([`record`]). [`ledger`] is the set of
//! records of one library, and [`decide`] says what a set means. [`control`]
//! keeps the sets of this device, and [`authorize`] is what every entry of the
//! network asks.
//!
//! The design is in `docs/design/library-access-and-shared-editing.md`, and
//! `docs/core/library-access.mdx` describes what is built.

mod authorize;
pub mod control;
pub mod decide;
pub mod ledger;
pub mod record;

pub use authorize::{authorize, Action, Refused, Resource};
pub use control::{AccessControl, AccessError, AccessQuestion, AccessRequest, StandingChoice};
pub use record::Role;
