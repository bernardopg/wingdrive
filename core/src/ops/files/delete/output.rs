//! File delete operation output types

use crate::infra::action::output::ActionOutputTrait;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Output from file delete action dispatch
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileDeleteOutput {
	pub job_id: Uuid,
	pub targets_count: usize,
}

impl FileDeleteOutput {
	pub fn new(job_id: Uuid, targets_count: usize) -> Self {
		Self {
			job_id,
			targets_count,
		}
	}
}

impl ActionOutputTrait for FileDeleteOutput {
	fn to_json(&self) -> serde_json::Value {
		serde_json::to_value(self).unwrap_or(serde_json::Value::Null)
	}

	fn display_message(&self) -> String {
		format!(
			"Dispatched file delete job {} for {} file(s)",
			self.job_id, self.targets_count
		)
	}

	fn output_type(&self) -> &'static str {
		"file.delete.dispatched"
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn dispatched_delete_reports_its_job_and_target_count() {
		let job_id = Uuid::from_u128(6);
		let output = FileDeleteOutput::new(job_id, 2);
		assert_eq!(output.output_type(), "file.delete.dispatched");
		assert_eq!(
			output.display_message(),
			format!("Dispatched file delete job {job_id} for 2 file(s)")
		);
		let value = output.to_json();
		assert_eq!(
			value,
			serde_json::json!({ "job_id": job_id, "targets_count": 2 })
		);
		let decoded: FileDeleteOutput = serde_json::from_value(value).unwrap();
		assert_eq!(decoded.targets_count, 2);
	}
}
