//! File copy operation output types

use crate::infra::action::output::ActionOutputTrait;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Output from file copy action dispatch
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileCopyActionOutput {
	pub job_id: Uuid,
	pub sources_count: usize,
	pub destination: String,
}

impl FileCopyActionOutput {
	pub fn new(job_id: Uuid, sources_count: usize, destination: String) -> Self {
		Self {
			job_id,
			sources_count,
			destination,
		}
	}
}

impl ActionOutputTrait for FileCopyActionOutput {
	fn to_json(&self) -> serde_json::Value {
		serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
	}

	fn display_message(&self) -> String {
		format!(
			"Dispatched file copy job {} for {} source(s) to {}",
			self.job_id, self.sources_count, self.destination
		)
	}

	fn output_type(&self) -> &'static str {
		"file.copy.dispatched"
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn dispatched_copy_reports_its_job_sources_and_destination() {
		let job_id = Uuid::from_u128(5);
		let output = FileCopyActionOutput::new(job_id, 3, "/backup".to_string());
		assert_eq!(output.output_type(), "file.copy.dispatched");
		assert_eq!(
			output.display_message(),
			format!("Dispatched file copy job {job_id} for 3 source(s) to /backup")
		);
		assert_eq!(
			output.to_json(),
			serde_json::json!({
				"job_id": job_id,
				"sources_count": 3,
				"destination": "/backup",
			})
		);
	}
}
