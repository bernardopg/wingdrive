//! # RPC validation contracts
//!
//! Exercise registered handlers and action validation with an isolated library so
//! malformed client input cannot reach filesystem operations.

mod helpers;

#[path = "rpc_validation/cloud_volume.rs"]
mod cloud_volume;

use std::time::Duration;

use serde_json::json;
use uuid::Uuid;

use helpers::IndexingHarnessBuilder;
use wing_core::{
	domain::addressing::WingPath,
	infra::{
		action::{error::ActionError, LibraryAction},
		api::{dispatcher::ApiDispatcher, error::ApiError, PermissionSet, SessionContext},
		wire::registry::{CORE_ACTIONS, CORE_QUERIES, LIBRARY_ACTIONS, LIBRARY_QUERIES},
	},
	ops::{
		core::status::query::CoreStatusQuery,
		files::{
			create_folder::{action::CreateFolderAction, input::CreateFolderInput},
			query::file_by_id::FileByIdQuery,
		},
	},
};

#[tokio::test]
async fn every_registered_handler_rejects_scalar_payloads_without_panicking() -> anyhow::Result<()>
{
	let harness = IndexingHarnessBuilder::new("rpc_malformed")
		.disable_watcher()
		.build()
		.await?;
	let session = SessionContext::device_session(harness.device_id, "contract".into())
		.with_library(harness.library.id());
	for (method, handler) in CORE_ACTIONS.iter() {
		let result = tokio::time::timeout(
			Duration::from_secs(5),
			handler(harness.core.context.clone(), json!(true)),
		)
		.await?;
		assert!(result.is_err(), "{method} accepted a boolean payload");
	}
	for (method, handler) in LIBRARY_ACTIONS.iter() {
		let result = tokio::time::timeout(
			Duration::from_secs(5),
			handler(harness.core.context.clone(), session.clone(), json!(true)),
		)
		.await?;
		assert!(result.is_err(), "{method} accepted a boolean payload");
	}
	for registry in [&*CORE_QUERIES, &*LIBRARY_QUERIES] {
		for (method, handler) in registry {
			let result = tokio::time::timeout(
				Duration::from_secs(5),
				handler(harness.core.context.clone(), session.clone(), json!(true)),
			)
			.await?;
			assert!(result.is_err(), "{method} accepted a boolean payload");
		}
	}
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn dispatcher_distinguishes_missing_library_from_invalid_payload() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("rpc_context")
		.disable_watcher()
		.build()
		.await?;
	let dispatcher = ApiDispatcher::new(harness.core.context.clone());
	let execute = wing_core::infra::daemon::rpc::RpcServer::execute_json_operation;
	let error = execute("query:missing.contract", None, json!({}), &harness.core)
		.await
		.unwrap_err();
	assert_eq!(error, "Unknown method: query:missing.contract");
	for (method, expected) in [
		("query:files.by_id", "Library ID required for library query"),
		(
			"action:files.createFolder.input",
			"Library ID required for library action",
		),
	] {
		let error = execute(method, None, json!({}), &harness.core)
			.await
			.unwrap_err();
		assert_eq!(error, expected);
	}
	let session = SessionContext::device_session(harness.device_id, "contract".into());
	let error = dispatcher
		.execute_library_query::<FileByIdQuery>(FileByIdQuery::new(Uuid::nil()), session.clone())
		.await
		.unwrap_err();
	assert!(matches!(error, ApiError::NoLibrarySelected));
	assert_eq!(error.status_code(), 404);
	let absent_id = Uuid::from_u128(7);
	let error = dispatcher
		.execute_library_query::<FileByIdQuery>(
			FileByIdQuery::new(Uuid::nil()),
			session.clone().with_library(absent_id),
		)
		.await
		.unwrap_err();
	assert!(
		matches!(&error, ApiError::LibraryNotFound { library_id } if library_id == &absent_id.to_string())
	);
	assert_eq!(error.status_code(), 404);
	let handler = LIBRARY_QUERIES["query:files.by_id"];
	let error = handler(
		harness.core.context.clone(),
		session.clone(),
		json!({"file_id": "not-a-uuid"}),
	)
	.await
	.unwrap_err();
	assert!(
		error.contains("UUID") || error.contains("invalid character"),
		"{error}"
	);
	let error = handler(
		harness.core.context.clone(),
		session,
		json!({"file_id": Uuid::nil()}),
	)
	.await
	.unwrap_err();
	assert_eq!(error, "No library selected");
	let session = SessionContext::device_session(harness.device_id, "contract".into())
		.with_library(harness.library.id());
	let value = handler(
		harness.core.context.clone(),
		session,
		json!({"file_id": Uuid::nil()}),
	)
	.await
	.map_err(anyhow::Error::msg)?;
	assert_eq!(value, serde_json::Value::Null);
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn dispatcher_preserves_action_validation_and_missing_library_details() -> anyhow::Result<()>
{
	let harness = IndexingHarnessBuilder::new("rpc_action_errors")
		.disable_watcher()
		.build()
		.await?;
	let dispatcher = ApiDispatcher::new(harness.core.context.clone());
	let session = dispatcher
		.create_base_session()
		.map_err(anyhow::Error::msg)?;
	assert_eq!(session.auth.device_id, harness.core.device.device_id()?);
	assert_eq!(session.current_library_id, None);
	let parent = WingPath::physical("local".into(), harness.temp_path());
	let error = ApiDispatcher::permissive(harness.core.context.clone())
		.execute_library_action::<CreateFolderAction>(
			CreateFolderInput::new(parent.clone(), "valid"),
			session.clone(),
		)
		.await
		.unwrap_err();
	assert_eq!(serde_json::to_value(&error)?, json!("NoLibrarySelected"));
	assert_eq!(error.status_code(), 404);

	let missing = Uuid::new_v4();
	let error = dispatcher
		.execute_library_action::<CreateFolderAction>(
			CreateFolderInput::new(parent.clone(), "valid"),
			session.clone().with_library(missing),
		)
		.await
		.unwrap_err();
	assert_eq!(
		serde_json::to_value(&error)?,
		json!({"LibraryNotFound": {"library_id": missing.to_string()}})
	);
	assert_eq!(error.status_code(), 404);
	assert!(!harness.temp_path().join("valid").exists());

	let error = dispatcher
		.execute_library_action::<CreateFolderAction>(
			CreateFolderInput::new(parent, ""),
			session.with_library(harness.library.id()),
		)
		.await
		.unwrap_err();
	let value = serde_json::to_value(&error)?;
	assert!(value["InvalidInput"]["details"]
		.as_str()
		.unwrap()
		.starts_with("name:"));
	assert_eq!(error.status_code(), 400);

	let mut read_only = dispatcher
		.create_base_session()
		.map_err(anyhow::Error::msg)?
		.with_library(harness.library.id());
	read_only.permissions = PermissionSet::read_only();
	let status = dispatcher
		.execute_core_query::<CoreStatusQuery>((), read_only.clone())
		.await?;
	assert_eq!(status.device_info.id, read_only.auth.device_id);
	assert!(status
		.libraries
		.iter()
		.any(|library| library.id == harness.library.id()));
	let error = dispatcher
		.execute_library_action::<CreateFolderAction>(
			CreateFolderInput::new(
				WingPath::physical("local".into(), harness.temp_path()),
				"denied",
			),
			read_only,
		)
		.await
		.unwrap_err();
	assert_eq!(error.status_code(), 403);
	assert_eq!(
		serde_json::to_value(error)?,
		json!({"InsufficientPermissions": {"reason": "Operation not allowed"}})
	);
	assert!(!harness.temp_path().join("denied").exists());
	harness.shutdown().await
}

/// Collects formatted log lines so a test can check what the dispatcher reports.
#[derive(Clone, Default)]
struct LogCapture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
	fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
		self.0.lock().unwrap().extend_from_slice(buf);
		Ok(buf.len())
	}

	fn flush(&mut self) -> std::io::Result<()> {
		Ok(())
	}
}

impl LogCapture {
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

#[tokio::test]
async fn dispatcher_runs_each_operation_kind_and_logs_the_request() -> anyhow::Result<()> {
	use wing_core::{
		infra::api::AuthLevel,
		ops::{
			core::ephemeral_status::{EphemeralCacheResetAction, EphemeralCacheResetInput},
			libraries::info::{query::LibraryInfoQueryInput, LibraryInfoQuery},
		},
	};

	let harness = IndexingHarnessBuilder::new("rpc_dispatch_kinds")
		.disable_watcher()
		.build()
		.await?;
	let capture = LogCapture::default();
	let _guard = capture.install();
	let dispatcher = ApiDispatcher::new(harness.core.context.clone());
	assert!(std::sync::Arc::ptr_eq(
		dispatcher.core_context(),
		&harness.core.context
	));
	let session = dispatcher
		.create_base_session()
		.map_err(anyhow::Error::msg)?
		.with_library(harness.library.id());
	let request_id = session.request_metadata.request_id.to_string();

	// Core actions: the input is validated by the action, the result is returned as is.
	let error = dispatcher
		.execute_core_action::<EphemeralCacheResetAction>(
			EphemeralCacheResetInput { confirm: false },
			session.clone(),
		)
		.await
		.unwrap_err();
	assert_eq!(
		serde_json::to_value(&error)?,
		json!({"InvalidInput": {"details": "Reset must be confirmed"}})
	);
	let reset = dispatcher
		.execute_core_action::<EphemeralCacheResetAction>(
			EphemeralCacheResetInput { confirm: true },
			session.clone(),
		)
		.await?;
	assert!(
		reset.message.starts_with("Ephemeral cache reset."),
		"{}",
		reset.message
	);

	// A session without authentication cannot run a core action.
	let mut anonymous = session.clone();
	anonymous.auth.authentication_level = AuthLevel::None;
	let error = dispatcher
		.execute_core_action::<EphemeralCacheResetAction>(
			EphemeralCacheResetInput { confirm: true },
			anonymous,
		)
		.await
		.unwrap_err();
	assert_eq!(error.status_code(), 401);

	let output = dispatcher
		.execute_library_action::<CreateFolderAction>(
			CreateFolderInput::new(
				WingPath::physical("local".into(), harness.temp_path()),
				"dispatched",
			),
			session.clone(),
		)
		.await?;
	assert!(harness.temp_path().join("dispatched").is_dir());
	let created = output.folder_path.as_local_path().unwrap();
	assert!(created.ends_with("dispatched") && created.is_dir());

	let info = dispatcher
		.execute_library_query::<LibraryInfoQuery>(LibraryInfoQueryInput, session.clone())
		.await?;
	assert_eq!(info.id, harness.library.id());
	let status = dispatcher
		.execute_core_query::<CoreStatusQuery>((), session.clone())
		.await?;
	assert_eq!(status.device_info.id, session.auth.device_id);

	let logs = capture.text();
	for message in [
		"Executing core action",
		"Core action completed successfully",
		"Executing library action",
		"Library action completed successfully",
		"Executing library query",
		"Executing core query",
	] {
		assert!(logs.contains(message), "missing {message:?} in {logs}");
	}
	assert!(logs.contains(&request_id), "{logs}");
	drop(_guard);
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn folder_validation_rejects_invalid_names_and_address_kinds() -> anyhow::Result<()> {
	let harness = IndexingHarnessBuilder::new("folder_validation")
		.disable_watcher()
		.build()
		.await?;
	for name in ["", ".", "..", "../escape", "a\\b", "bad\0name", "bad:name"] {
		let action = CreateFolderAction::from_input(CreateFolderInput::new(
			WingPath::local(harness.temp_path()),
			name,
		))
		.unwrap();
		assert!(
			matches!(action.validate(&harness.library, harness.core.context.clone()).await, Err(ActionError::Validation { field, .. }) if field == "name"),
			"{name:?}"
		);
	}
	for parent in [
		WingPath::content(Uuid::nil()),
		WingPath::from_uri("sidecar://00000000-0000-0000-0000-000000000000/ocr/default.json")?,
	] {
		let action = CreateFolderAction::new(parent, "new folder");
		assert!(
			matches!(action.validate(&harness.library, harness.core.context.clone()).await, Err(ActionError::Validation { field, .. }) if field == "parent")
		);
	}
	let input: CreateFolderInput = serde_json::from_value(
		json!({"parent": WingPath::local(harness.temp_path()), "name": "café"}),
	)?;
	assert!(input.items.is_empty());
	let action = CreateFolderAction::from_input(input).unwrap();
	action
		.validate(&harness.library, harness.core.context.clone())
		.await?;
	let output = action
		.execute(harness.library.clone(), harness.core.context.clone())
		.await?;
	assert!(output.folder_path.as_local_path().unwrap().is_dir());
	let value = serde_json::to_value(&output)?;
	assert_eq!(
		value["folder_path"],
		serde_json::to_value(WingPath::local(harness.temp_path().join("café")))?
	);
	// The folder is journaled so it can be undone; the id is a fresh UUID.
	assert!(value["undo_id"]
		.as_str()
		.is_some_and(|id| Uuid::parse_str(id).is_ok()));
	harness.shutdown().await?;
	Ok(())
}

#[tokio::test]
async fn cloud_sync_update_preserves_null_and_clears_zero_interval() -> anyhow::Result<()> {
	use sea_orm::{ActiveModelTrait, Set};
	use wing_core::infra::{daemon::rpc::RpcServer, db::entities::cloud_sync_pair};

	let harness = IndexingHarnessBuilder::new("cloud_sync_interval")
		.disable_watcher()
		.build()
		.await?;
	let id = Uuid::new_v4();
	let now = wing_core::timestamp::Timestamp::now();
	cloud_sync_pair::ActiveModel {
		uuid: Set(id),
		name: Set("Backup".into()),
		local_path: Set(harness.temp_path().to_string_lossy().into_owned()),
		remote_service: Set("gdrive".into()),
		remote_identifier: Set("fixture@example.test".into()),
		remote_path: Set("Backup".into()),
		mode: Set("two_way".into()),
		propagate_deletes: Set(false),
		interval_minutes: Set(Some(60)),
		enabled: Set(true),
		created_at: Set(now),
		updated_at: Set(now),
		..Default::default()
	}
	.insert(harness.library.db().conn())
	.await?;

	let update = |payload| {
		RpcServer::execute_json_operation(
			"action:cloud_sync.update.input",
			Some(harness.library.id()),
			payload,
			&harness.core,
		)
	};
	let result = update(json!({"id": id, "enabled": false, "interval_minutes": null}))
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(result["enabled"], false);
	assert_eq!(result["interval_minutes"], 60);

	let result = update(json!({"id": id, "interval_minutes": 15}))
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(result["interval_minutes"], 15);
	assert!(update(json!({"id": id, "interval_minutes": 1}))
		.await
		.is_err());

	let result = update(json!({"id": id, "interval_minutes": 0}))
		.await
		.map_err(anyhow::Error::msg)?;
	assert_eq!(result["interval_minutes"], serde_json::Value::Null);

	harness.shutdown().await?;
	Ok(())
}
