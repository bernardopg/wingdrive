use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct JobInfoOutput {
	pub id: Uuid,
	pub name: String,
	pub status: crate::infra::job::types::JobStatus,
	pub progress: f32,
	pub created_at: crate::timestamp::Timestamp,
	pub started_at: Option<crate::timestamp::Timestamp>,
	pub completed_at: Option<crate::timestamp::Timestamp>,
	pub error_message: Option<String>,
}
