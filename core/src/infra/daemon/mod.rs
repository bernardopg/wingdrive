//! Client-agnostic daemon infrastructure

pub mod bootstrap;
pub mod client;
pub mod event_buffer;
pub mod health;
pub mod rpc;
pub mod types;

pub use wing_daemon_address as address;
