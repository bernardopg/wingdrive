//! API middleware pipeline for cross-cutting concerns
//!
//! Middleware allows for composable handling of cross-cutting concerns
//! like logging, metrics, rate limiting, caching, etc.

use super::{error::ApiResult, session::SessionContext};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tracing::{debug, info};

/// Middleware trait for composable request handling
#[async_trait::async_trait]
pub trait ApiMiddleware: Send + Sync {
	/// Process a request through this middleware layer
	async fn process<F, Fut, T>(
		&self,
		session: &SessionContext,
		operation_name: &str,
		next: F,
	) -> ApiResult<T>
	where
		F: FnOnce() -> Fut + Send,
		Fut: Future<Output = ApiResult<T>> + Send,
		T: Send,
	{
		// Default implementation just calls next
		next().await
	}
}

/// Logging middleware - logs all API operations
pub struct LoggingMiddleware;

#[async_trait::async_trait]
impl ApiMiddleware for LoggingMiddleware {
	async fn process<F, Fut, T>(
		&self,
		session: &SessionContext,
		operation_name: &str,
		next: F,
	) -> ApiResult<T>
	where
		F: FnOnce() -> Fut + Send,
		Fut: Future<Output = ApiResult<T>> + Send,
		T: Send,
	{
		let start = std::time::Instant::now();

		info!(
			request_id = %session.request_metadata.request_id,
			operation = operation_name,
			device_id = %session.auth.device_id,
			library_id = ?session.current_library_id,
			"API operation starting"
		);

		let result = next().await;
		let duration = start.elapsed();

		match &result {
			Ok(_) => {
				info!(
					request_id = %session.request_metadata.request_id,
					operation = operation_name,
					duration_ms = duration.as_millis(),
					"API operation completed successfully"
				);
			}
			Err(e) => {
				debug!(
					request_id = %session.request_metadata.request_id,
					operation = operation_name,
					duration_ms = duration.as_millis(),
					error = %e,
					"API operation failed"
				);
			}
		}

		result
	}
}

/// Metrics middleware - tracks operation metrics
pub struct MetricsMiddleware {
	// Future: metrics collectors, counters, histograms
}

#[async_trait::async_trait]
impl ApiMiddleware for MetricsMiddleware {
	async fn process<F, Fut, T>(
		&self,
		session: &SessionContext,
		operation_name: &str,
		next: F,
	) -> ApiResult<T>
	where
		F: FnOnce() -> Fut + Send,
		Fut: Future<Output = ApiResult<T>> + Send,
		T: Send,
	{
		let start = std::time::Instant::now();
		let result = next().await;
		let duration = start.elapsed();

		// Future: Record metrics
		// self.record_operation_duration(operation_name, duration);
		// self.record_operation_result(operation_name, result.is_ok());

		debug!(
			operation = operation_name,
			duration_ms = duration.as_millis(),
			success = result.is_ok(),
			"Operation metrics recorded"
		);

		result
	}
}

/// Rate limiting middleware - prevents abuse
pub struct RateLimitMiddleware {
	// Future: rate limiters per device/user/operation
}

#[async_trait::async_trait]
impl ApiMiddleware for RateLimitMiddleware {
	async fn process<F, Fut, T>(
		&self,
		session: &SessionContext,
		operation_name: &str,
		next: F,
	) -> ApiResult<T>
	where
		F: FnOnce() -> Fut + Send,
		Fut: Future<Output = ApiResult<T>> + Send,
		T: Send,
	{
		// Future: Check rate limits
		// if self.is_rate_limited(&session.auth.device_id, operation_name).await {
		//     return Err(ApiError::RateLimitExceeded { retry_after_seconds: 60 });
		// }

		let result = next().await;

		// Future: Update rate limit counters
		// self.record_request(&session.auth.device_id, operation_name).await;

		result
	}
}

/// Middleware pipeline for composing multiple middleware layers
pub struct MiddlewarePipeline {
	// For now, use concrete types instead of trait objects
	// Future: Consider using an enum for known middleware types
	logging: Option<LoggingMiddleware>,
	metrics: Option<MetricsMiddleware>,
	rate_limit: Option<RateLimitMiddleware>,
}

impl MiddlewarePipeline {
	/// Create a new middleware pipeline
	pub fn new() -> Self {
		Self {
			logging: None,
			metrics: None,
			rate_limit: None,
		}
	}

	/// Add logging middleware
	pub fn with_logging(mut self) -> Self {
		self.logging = Some(LoggingMiddleware);
		self
	}

	/// Add metrics middleware
	pub fn with_metrics(mut self) -> Self {
		self.metrics = Some(MetricsMiddleware {});
		self
	}

	/// Add rate limiting middleware
	pub fn with_rate_limiting(mut self) -> Self {
		self.rate_limit = Some(RateLimitMiddleware {});
		self
	}

	/// Execute a request through the middleware pipeline
	pub async fn execute<F, Fut, T>(
		&self,
		session: &SessionContext,
		operation_name: &str,
		handler: F,
	) -> ApiResult<T>
	where
		F: FnOnce() -> Fut + Send,
		Fut: Future<Output = ApiResult<T>> + Send,
		T: Send,
	{
		// For now, just execute the handler directly
		// Future: Chain middleware layers properly
		handler().await
	}

	/// Create the default middleware pipeline
	pub fn default_pipeline() -> Self {
		Self::new()
			.with_logging()
			.with_metrics()
			.with_rate_limiting()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::infra::api::error::ApiError;
	use std::{
		io::Write,
		sync::{
			atomic::{AtomicUsize, Ordering},
			Mutex,
		},
	};
	use uuid::Uuid;

	/// Collects the formatted log lines of one test.
	#[derive(Clone, Default)]
	struct Capture(Arc<Mutex<Vec<u8>>>);

	impl Write for Capture {
		fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
			self.0.lock().unwrap().extend_from_slice(buf);
			Ok(buf.len())
		}

		fn flush(&mut self) -> std::io::Result<()> {
			Ok(())
		}
	}

	impl Capture {
		fn install(&self) -> tracing::subscriber::DefaultGuard {
			let writer = self.clone();
			tracing::subscriber::set_default(
				tracing_subscriber::fmt()
					.with_max_level(tracing::Level::TRACE)
					.with_ansi(false)
					.with_writer(move || writer.clone())
					.finish(),
			)
		}

		fn text(&self) -> String {
			String::from_utf8_lossy(&self.0.lock().unwrap()).into_owned()
		}
	}

	struct Passthrough;

	#[async_trait::async_trait]
	impl ApiMiddleware for Passthrough {}

	fn session() -> SessionContext {
		SessionContext::device_session(Uuid::from_u128(1), "middleware".into())
			.with_library(Uuid::from_u128(2))
	}

	#[tokio::test]
	async fn default_process_runs_the_handler_once_and_returns_its_result() {
		let calls = AtomicUsize::new(0);
		let session = session();
		let value = Passthrough
			.process(&session, "files.copy", || async {
				calls.fetch_add(1, Ordering::SeqCst);
				Ok::<_, ApiError>(7)
			})
			.await
			.unwrap();
		assert_eq!(value, 7);
		let error = Passthrough
			.process(&session, "files.copy", || async {
				calls.fetch_add(1, Ordering::SeqCst);
				Err::<u8, _>(ApiError::Timeout)
			})
			.await
			.unwrap_err();
		assert!(matches!(error, ApiError::Timeout));
		assert_eq!(calls.load(Ordering::SeqCst), 2);
	}

	#[tokio::test]
	async fn logging_records_the_start_and_the_outcome_of_each_operation() {
		let capture = Capture::default();
		let _guard = capture.install();
		let session = session();

		let value = LoggingMiddleware
			.process(&session, "files.copy", || async {
				Ok::<_, ApiError>("done")
			})
			.await
			.unwrap();
		assert_eq!(value, "done");
		let error = LoggingMiddleware
			.process(&session, "files.delete", || async {
				Err::<(), _>(ApiError::invalid_input("empty name"))
			})
			.await
			.unwrap_err();
		assert!(matches!(error, ApiError::InvalidInput { .. }));

		let logs = capture.text();
		let request_id = session.request_metadata.request_id.to_string();
		assert_eq!(logs.matches("API operation starting").count(), 2, "{logs}");
		assert!(
			logs.contains("API operation completed successfully"),
			"{logs}"
		);
		assert!(logs.contains("API operation failed"), "{logs}");
		assert!(logs.contains("Invalid input: empty name"), "{logs}");
		assert!(logs.contains(&request_id), "{logs}");
		assert!(logs.contains("files.copy") && logs.contains("files.delete"));
	}

	#[tokio::test]
	async fn metrics_record_success_and_failure_without_changing_the_result() {
		let capture = Capture::default();
		let _guard = capture.install();
		let session = session();
		let metrics = MetricsMiddleware {};

		assert_eq!(
			metrics
				.process(&session, "tags.search", || async { Ok::<_, ApiError>(3) })
				.await
				.unwrap(),
			3
		);
		let error = metrics
			.process(&session, "tags.search", || async {
				Err::<u8, _>(ApiError::NoLibrarySelected)
			})
			.await
			.unwrap_err();
		assert!(matches!(error, ApiError::NoLibrarySelected));

		let logs = capture.text();
		assert_eq!(
			logs.matches("Operation metrics recorded").count(),
			2,
			"{logs}"
		);
		assert!(logs.contains("success=true"), "{logs}");
		assert!(logs.contains("success=false"), "{logs}");
	}

	#[tokio::test]
	async fn rate_limiting_passes_every_request_through_for_now() {
		let session = session();
		let limiter = RateLimitMiddleware {};
		for attempt in 0..3u8 {
			let value = limiter
				.process(&session, "files.copy", move || async move {
					Ok::<_, ApiError>(attempt)
				})
				.await
				.unwrap();
			assert_eq!(value, attempt);
		}
		let error = limiter
			.process(&session, "files.copy", || async {
				Err::<(), _>(ApiError::RateLimitExceeded {
					retry_after_seconds: 30,
				})
			})
			.await
			.unwrap_err();
		assert_eq!(error.status_code(), 429);
	}

	#[tokio::test]
	async fn pipeline_builders_enable_each_layer_and_execute_runs_the_handler() {
		let empty = MiddlewarePipeline::new();
		assert!(empty.logging.is_none() && empty.metrics.is_none() && empty.rate_limit.is_none());
		let partial = MiddlewarePipeline::new().with_metrics();
		assert!(partial.logging.is_none() && partial.metrics.is_some());
		let full = MiddlewarePipeline::default_pipeline();
		assert!(full.logging.is_some() && full.metrics.is_some() && full.rate_limit.is_some());

		let session = session();
		let calls = AtomicUsize::new(0);
		let value = full
			.execute(&session, "files.copy", || async {
				calls.fetch_add(1, Ordering::SeqCst);
				Ok::<_, ApiError>("copied")
			})
			.await
			.unwrap();
		assert_eq!(value, "copied");
		assert_eq!(calls.load(Ordering::SeqCst), 1);
		let error = empty
			.execute(&session, "files.copy", || async {
				Err::<(), _>(ApiError::resource_not_found("file", "42"))
			})
			.await
			.unwrap_err();
		assert_eq!(error.to_string(), "Resource not found: file 42");
	}
}
