//! Logging utilities for networking operations

use async_trait::async_trait;

/// Trait for network logging
#[async_trait]
pub trait NetworkLogger: Send + Sync {
	async fn info(&self, message: &str);
	async fn warn(&self, message: &str);
	async fn error(&self, message: &str);
	async fn debug(&self, message: &str);
}

/// Silent logger that discards all messages
pub struct SilentLogger;

#[async_trait]
impl NetworkLogger for SilentLogger {
	async fn info(&self, _message: &str) {}
	async fn warn(&self, _message: &str) {}
	async fn error(&self, _message: &str) {}
	async fn debug(&self, _message: &str) {}
}

/// Logger that writes through `tracing`, so `RUST_LOG` filters networking messages like
/// every other log line and they carry a timestamp.
pub struct ConsoleLogger;

#[async_trait]
impl NetworkLogger for ConsoleLogger {
	async fn info(&self, message: &str) {
		tracing::info!(target: "wing_core::service::network", "{}", message);
	}

	async fn warn(&self, message: &str) {
		tracing::warn!(target: "wing_core::service::network", "{}", message);
	}

	async fn error(&self, message: &str) {
		tracing::error!(target: "wing_core::service::network", "{}", message);
	}

	async fn debug(&self, message: &str) {
		tracing::debug!(target: "wing_core::service::network", "{}", message);
	}
}
