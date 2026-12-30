mod draft;
mod request;

pub use draft::SidecarDraft;
pub(crate) use draft::SCRATCH_DIR;

use std::{
	collections::{HashMap, HashSet},
	path::{Path, PathBuf},
	sync::Arc,
};

use anyhow::Result;

use sea_orm::{
	entity::prelude::*, ActiveValue, Condition, QueryFilter, QuerySelect, TransactionTrait,
};
use tokio::sync::{Mutex, RwLock};
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::{
	context::CoreContext,
	infra::{
		db::entities::{
			sidecar::{self, Entity as Sidecar},
			sidecar_availability::{self, Entity as SidecarAvailability},
		},
		job::types::JobId,
	},
	library::Library,
	ops::{
		media::proxy::Encoders,
		sidecar::{
			SidecarFormat, SidecarKind, SidecarPath, SidecarPathBuilder, SidecarRecipe,
			SidecarStatus, SidecarVariant,
		},
	},
};
use draft::Claims;
use request::Generator;

/// One sidecar file of one library.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct SidecarKey {
	library: Uuid,
	content: Uuid,
	kind: &'static str,
	variant: String,
}

impl SidecarKey {
	fn new(
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) -> Self {
		Self {
			library: library.id(),
			content: *content_uuid,
			kind: kind.as_str(),
			variant: variant.as_str().to_string(),
		}
	}
}

/// Manages the Virtual Sidecar System
pub struct SidecarManager {
	context: Arc<CoreContext>,
	/// Path builders per library
	path_builders: RwLock<HashMap<Uuid, Arc<SidecarPathBuilder>>>,
	/// The job generating each requested sidecar. A pending row outlives its job
	/// when that job is cancelled or fails, so the row alone cannot tell whether
	/// anything is still working on it.
	generation_jobs: Mutex<HashMap<SidecarKey, JobId>>,
	claims: Claims,
	encoders: Encoders,
	/// Names the scratch folder of this run of the app.
	run: String,
}

impl SidecarManager {
	/// Create a new sidecar manager
	pub fn new(context: Arc<CoreContext>) -> Self {
		Self {
			context,
			path_builders: RwLock::new(HashMap::new()),
			generation_jobs: Mutex::new(HashMap::new()),
			claims: Claims::default(),
			encoders: Encoders::default(),
			run: Uuid::new_v4().to_string(),
		}
	}

	/// The hardware encoders of this device. They are kept here, so that every job and the watcher
	/// share one check.
	pub(crate) fn encoders(&self) -> &Encoders {
		&self.encoders
	}

	/// Initialize path builder for a library
	pub async fn init_library(&self, library: &Library) -> Result<()> {
		let library_path = library.path();
		let sidecars_dir = library_path.join("sidecars");

		info!(
			"Initializing sidecar manager for library {} at path: {}",
			library.id(),
			library_path.display()
		);

		// Ensure sidecars directory exists
		tokio::fs::create_dir_all(&sidecars_dir)
			.await
			.map_err(|e| {
				error!(
					"Failed to create sidecars directory {}: {}",
					sidecars_dir.display(),
					e
				);
				e
			})?;
		self.remove_stale_scratch(&sidecars_dir).await;

		// Create path builder
		let builder = Arc::new(SidecarPathBuilder::new(&library_path));

		let mut builders = self.path_builders.write().await;
		builders.insert(library.id(), builder);

		info!(
			"Successfully initialized sidecar manager for library {} (path builders count: {})",
			library.id(),
			builders.len()
		);
		Ok(())
	}

	/// Remove path builder for a library
	pub async fn deinit_library(&self, library_id: &Uuid) {
		let mut builders = self.path_builders.write().await;
		builders.remove(library_id);

		info!("Deinitialized sidecar manager for library {}", library_id);
	}

	/// Get path builder for a library
	async fn get_path_builder(&self, library_id: &Uuid) -> Result<Arc<SidecarPathBuilder>> {
		let builders = self.path_builders.read().await;
		builders
			.get(library_id)
			.cloned()
			.ok_or_else(|| anyhow::anyhow!("Library {} not initialized", library_id))
	}

	/// Compute sidecar path
	pub async fn compute_path(
		&self,
		library_id: &Uuid,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
	) -> Result<SidecarPath> {
		let builder = self.get_path_builder(library_id).await?;
		SidecarVariant::parse(variant.as_str()).map_err(anyhow::Error::msg)?;
		Ok(builder.build(content_uuid, kind, variant, format))
	}

	/// Check if a sidecar exists in the filesystem
	pub async fn exists(
		&self,
		library_id: &Uuid,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
	) -> Result<bool> {
		let path = self
			.compute_path(library_id, content_uuid, kind, variant, format)
			.await?;
		Ok(tokio::fs::try_exists(&path.absolute_path).await?)
	}

	/// Whether this device has the file, made by the recipe of this build.
	async fn is_current(
		&self,
		library: &Library,
		path: &SidecarPath,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) -> Result<bool> {
		if !tokio::fs::try_exists(&path.absolute_path).await? {
			return Ok(false);
		}
		let Some(recipe) = SidecarRecipe::for_kind(kind) else {
			return Ok(true);
		};
		let recorded = self
			.local_availability(library, content_uuid, kind, variant)
			.await?
			.and_then(|row| row.recipe);
		Ok(recipe.made(recorded.as_deref()))
	}

	/// The sidecars of a kind that this device made with an older recipe.
	///
	/// A batch job reads this once instead of asking for every file.
	pub async fn outdated(
		&self,
		library: &Library,
		kind: &SidecarKind,
	) -> Result<HashSet<(Uuid, String)>> {
		let Some(recipe) = SidecarRecipe::for_kind(kind) else {
			return Ok(HashSet::new());
		};
		let device_uuid = self.context.device_manager.current_device().await.id;
		// SQL never matches NULL here, which keeps a whole library of older files out.
		let mut other =
			Condition::any().add(sidecar_availability::Column::Recipe.ne(recipe.to_string()));
		if !recipe.made(None) {
			other = other.add(sidecar_availability::Column::Recipe.is_null());
		}
		let rows: Vec<(Uuid, String, Option<String>)> = SidecarAvailability::find()
			.select_only()
			.column(sidecar_availability::Column::ContentUuid)
			.column(sidecar_availability::Column::Variant)
			.column(sidecar_availability::Column::Recipe)
			.filter(sidecar_availability::Column::DeviceUuid.eq(device_uuid))
			.filter(sidecar_availability::Column::Kind.eq(kind.as_str()))
			.filter(other)
			.into_tuple()
			.all(library.db().conn())
			.await?;
		Ok(rows
			.into_iter()
			.filter(|(_, _, recorded)| !recipe.made(recorded.as_deref()))
			.map(|(content, variant, _)| (content, variant))
			.collect())
	}

	/// Get sidecar presence for multiple content items
	pub async fn get_presence(
		&self,
		library: &Library,
		content_uuids: &[Uuid],
		kind: &SidecarKind,
		variants: &[SidecarVariant],
	) -> Result<HashMap<Uuid, HashMap<String, SidecarPresence>>> {
		let db = library.db();

		// Query database for local sidecars
		let sidecars = Sidecar::find()
			.filter(sidecar::Column::ContentUuid.is_in(content_uuids.to_vec()))
			.filter(sidecar::Column::Kind.eq(kind.as_str()))
			.filter(sidecar::Column::Variant.is_in(variants.iter().map(|v| v.as_str())))
			.all(db.conn())
			.await?;

		// Build presence map
		let mut presence_map: HashMap<Uuid, HashMap<String, SidecarPresence>> = HashMap::new();

		for sidecar in sidecars {
			let entry = presence_map
				.entry(sidecar.content_uuid)
				.or_insert_with(HashMap::new);

			let path = self
				.compute_path(
					&library.id(),
					&sidecar.content_uuid,
					&kind,
					&SidecarVariant::new(&sidecar.variant),
					&sidecar
						.format
						.as_str()
						.try_into()
						.map_err(|e: String| anyhow::anyhow!(e))?,
				)
				.await?;

			// Rows sync between devices, so a "ready" row can describe a file that
			// only a peer has. Reference sidecars live at their source entry instead.
			let local = sidecar.source_entry_id.is_some()
				|| tokio::fs::try_exists(&path.absolute_path).await?;

			entry.insert(
				sidecar.variant.clone(),
				SidecarPresence {
					local,
					path: local.then_some(path.relative_path),
					status: sidecar
						.status
						.as_str()
						.try_into()
						.map_err(|e: String| anyhow::anyhow!(e))?,
					devices: vec![],
				},
			);
		}

		// Query availability on other devices
		let availability = SidecarAvailability::find()
			.filter(sidecar_availability::Column::ContentUuid.is_in(content_uuids.to_vec()))
			.filter(sidecar_availability::Column::Kind.eq(kind.as_str()))
			.filter(
				sidecar_availability::Column::Variant.is_in(variants.iter().map(|v| v.as_str())),
			)
			.filter(sidecar_availability::Column::Has.eq(true))
			.all(db.conn())
			.await?;

		// Add remote device availability
		for avail in availability {
			let entry = presence_map
				.entry(avail.content_uuid)
				.or_insert_with(HashMap::new)
				.entry(avail.variant.clone())
				.or_insert(SidecarPresence {
					local: false,
					path: None,
					status: SidecarStatus::Pending,
					devices: vec![],
				});

			entry.devices.push(avail.device_uuid);
		}

		Ok(presence_map)
	}

	/// Get a sidecar, or enqueue its generation.
	///
	/// Content, kind, variant and the recipe of this build identify a request, and equal
	/// requests share one job. `Pending` is always recoverable: a call that finds nothing
	/// working on a missing or outdated file starts a job, whether the last one was
	/// cancelled, failed, or belonged to a daemon that has since restarted.
	pub async fn get_or_enqueue(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
	) -> Result<SidecarResult> {
		let path = self
			.compute_path(&library.id(), content_uuid, kind, variant, format)
			.await?;
		let key = SidecarKey::new(library, content_uuid, kind, variant);

		if self
			.is_current(library, &path, content_uuid, kind, variant)
			.await?
		{
			if let Some(_claim) = self.claims.try_claim(&key) {
				if let Err(e) = self
					.record_found(library, &path, content_uuid, kind, variant, format)
					.await
				{
					warn!("Could not record {}: {}", path.relative_path.display(), e);
				}
			}
			return Ok(SidecarResult::Ready(path.relative_path));
		}

		// Held through the dispatch so two callers cannot start the same work.
		let mut jobs = self.generation_jobs.lock().await;
		if let Some(id) = jobs.get(&key) {
			let job = library.jobs().get_job(*id).await;
			if job.is_some_and(|job| !job.status().is_terminal()) {
				return Ok(SidecarResult::Pending);
			}
			jobs.remove(&key);
		}
		// Whoever holds the claim is making this sidecar, for example a batch job.
		let Some(_claim) = self.claims.try_claim(&key) else {
			return Ok(SidecarResult::Pending);
		};
		// It can have been published between the first check and the claim.
		if self
			.is_current(library, &path, content_uuid, kind, variant)
			.await?
		{
			return Ok(SidecarResult::Ready(path.relative_path));
		}
		let existing = self.find_row(library, content_uuid, kind, variant).await?;
		if existing
			.as_ref()
			.is_some_and(|row| row.source_entry_id.is_some() && row.status == "ready")
		{
			return Ok(SidecarResult::Ready(path.relative_path));
		}

		let old_file = tokio::fs::try_exists(&path.absolute_path).await?;
		let job =
			match request::find_generator(library, content_uuid, kind, variant, format).await? {
				// Nothing can replace the file of an older recipe, so it stays the answer.
				Generator::Unsupported | Generator::NoSource if old_file => {
					return Ok(SidecarResult::Ready(path.relative_path));
				}
				Generator::Unsupported => return Ok(SidecarResult::Unsupported),
				Generator::NoSource => None,
				Generator::Job(job) => Some(job),
			};
		self.record_pending(
			library,
			content_uuid,
			kind,
			variant,
			format,
			&path,
			existing,
		)
		.await?;
		if let Some(job) = job {
			let handle = job
				.dispatch(library.jobs())
				.await
				.map_err(|e| anyhow::anyhow!("Failed to dispatch a job for {kind}: {e}"))?;
			info!(job = %handle.id(), "Making the {kind} sidecar {variant} of {content_uuid}");
			jobs.insert(key, handle.id());
		}
		Ok(SidecarResult::Pending)
	}

	/// Make sure a row describes the sidecar being generated.
	///
	/// A failed row goes back to pending in place, because content, kind and
	/// variant are unique. A "ready" row keeps its status: it may describe a
	/// peer's copy, and rows sync between devices.
	#[allow(clippy::too_many_arguments)]
	async fn record_pending(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
		path: &SidecarPath,
		existing: Option<sidecar::Model>,
	) -> Result<()> {
		let db = library.db();
		if let Some(row) = existing {
			if row.status == "failed" {
				let mut active: sidecar::ActiveModel = row.into();
				active.status = ActiveValue::Set("pending".to_string());
				active.updated_at = ActiveValue::Set(crate::timestamp::Timestamp::now());
				active.update(db.conn()).await?;
			}
			return Ok(());
		}

		let sidecar = sidecar::ActiveModel {
			uuid: ActiveValue::Set(Uuid::new_v4()), // Generate UUID for sync
			content_uuid: ActiveValue::Set(*content_uuid),
			kind: ActiveValue::Set(kind.as_str().to_string()),
			variant: ActiveValue::Set(variant.as_str().to_string()),
			format: ActiveValue::Set(format.as_str().to_string()),
			rel_path: ActiveValue::Set(path.relative_path.to_string_lossy().to_string()),
			size: ActiveValue::Set(0),
			checksum: ActiveValue::Set(None),
			status: ActiveValue::Set("pending".to_string()),
			source: ActiveValue::Set(Some("sidecar_manager".to_string())),
			version: ActiveValue::Set(1),
			created_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
			updated_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
			..Default::default()
		};
		sidecar.insert(db.conn()).await?;
		Ok(())
	}

	async fn find_row(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) -> Result<Option<sidecar::Model>> {
		Ok(Sidecar::find()
			.filter(sidecar::Column::ContentUuid.eq(*content_uuid))
			.filter(sidecar::Column::Kind.eq(kind.as_str()))
			.filter(sidecar::Column::Variant.eq(variant.as_str()))
			.one(library.db().conn())
			.await?)
	}

	/// Records a finished file that has no "ready" row.
	///
	/// The app can stop between the move to the final path and the record. The caller
	/// holds the claim, so no generator is about to record the same file.
	async fn record_found(
		&self,
		library: &Library,
		path: &SidecarPath,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
	) -> Result<()> {
		let row = self.find_row(library, content_uuid, kind, variant).await?;
		if row.is_some_and(|row| row.status == "ready") {
			return Ok(());
		}
		let size = tokio::fs::metadata(&path.absolute_path).await?.len();
		self.record_sidecar(library, content_uuid, kind, variant, format, size, None)
			.await
	}

	/// Marks a pending request as failed, so that it does not look like work in progress.
	///
	/// A "ready" row stays: it describes the previous file or a copy that a peer has.
	pub(crate) async fn record_failure(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) {
		let update = Sidecar::update_many()
			.col_expr(sidecar::Column::Status, Expr::value("failed"))
			.col_expr(
				sidecar::Column::UpdatedAt,
				Expr::value(crate::timestamp::Timestamp::now()),
			)
			.filter(sidecar::Column::ContentUuid.eq(*content_uuid))
			.filter(sidecar::Column::Kind.eq(kind.as_str()))
			.filter(sidecar::Column::Variant.eq(variant.as_str()))
			.filter(sidecar::Column::Status.eq("pending"));
		if let Err(e) = update.exec(library.db().conn()).await {
			warn!("Could not record the failed {kind} sidecar {variant} of {content_uuid}: {e}");
		}
	}

	/// Create a reference sidecar that links to an existing entry
	/// This allows tracking files in their original locations without moving them
	pub async fn create_reference_sidecar(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		source_entry_id: i32,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
		size: u64,
		checksum: Option<String>,
	) -> Result<()> {
		let db = library.db();

		// For reference sidecars, we use the source entry's path
		// The rel_path will be empty as the file is not in our sidecar directory
		let sidecar = sidecar::ActiveModel {
			content_uuid: ActiveValue::Set(*content_uuid),
			kind: ActiveValue::Set(kind.as_str().to_string()),
			variant: ActiveValue::Set(variant.as_str().to_string()),
			format: ActiveValue::Set(format.as_str().to_string()),
			rel_path: ActiveValue::Set("".to_string()), // Empty for reference sidecars
			source_entry_id: ActiveValue::Set(Some(source_entry_id)),
			size: ActiveValue::Set(size as i64),
			checksum: ActiveValue::Set(checksum.clone()),
			status: ActiveValue::Set("ready".to_string()),
			source: ActiveValue::Set(Some("reference".to_string())),
			version: ActiveValue::Set(1),
			created_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
			updated_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
			..Default::default()
		};

		sidecar.insert(db.conn()).await?;

		// Update local availability
		self.update_local_availability(
			library,
			content_uuid,
			kind,
			variant,
			true,
			Some(size),
			checksum,
			None,
		)
		.await?;

		info!(
			"Created reference sidecar: {} {} {} for {} (entry_id: {})",
			kind.as_str(),
			variant.as_str(),
			format.as_str(),
			content_uuid,
			source_entry_id
		);

		Ok(())
	}

	/// Convert reference sidecars to owned sidecars by moving files
	pub async fn convert_reference_to_owned(
		&self,
		library: &Library,
		content_uuid: &Uuid,
	) -> Result<()> {
		let db = library.db();

		// Find all reference sidecars for this content
		let reference_sidecars = Sidecar::find()
			.filter(sidecar::Column::ContentUuid.eq(*content_uuid))
			.filter(sidecar::Column::SourceEntryId.is_not_null())
			.all(db.conn())
			.await?;

		for sidecar in reference_sidecars {
			if let Some(source_entry_id) = sidecar.source_entry_id {
				// Get the source entry to find the file path
				use crate::infra::db::entities::entry;
				let source_entry = entry::Entity::find_by_id(source_entry_id)
					.one(db.conn())
					.await?
					.ok_or_else(|| anyhow::anyhow!("Source entry not found"))?;

				// Compute the target sidecar path
				let kind = sidecar
					.kind
					.as_str()
					.try_into()
					.map_err(|e: String| anyhow::anyhow!(e))?;
				let variant = SidecarVariant::new(&sidecar.variant);
				let format = sidecar
					.format
					.as_str()
					.try_into()
					.map_err(|e: String| anyhow::anyhow!(e))?;

				let target_path = self
					.compute_path(&library.id(), content_uuid, &kind, &variant, &format)
					.await?;

				// Create parent directory
				if let Some(parent) = target_path.absolute_path.parent() {
					tokio::fs::create_dir_all(parent).await?;
				}

				// Move the file
				// Get the path from directory_paths for this entry
				use crate::infra::db::entities::directory_paths;
				let dir_path = directory_paths::Entity::find_by_id(source_entry_id)
					.one(db.conn())
					.await?
					.ok_or_else(|| anyhow::anyhow!("Directory path not found for entry"))?;

				let source_path = PathBuf::from(&dir_path.path);
				tokio::fs::rename(&source_path, &target_path.absolute_path).await?;

				// Update the sidecar record
				let mut active: sidecar::ActiveModel = sidecar.into();
				active.rel_path =
					ActiveValue::Set(target_path.relative_path.to_string_lossy().to_string());
				active.source_entry_id = ActiveValue::Set(None);
				active.source = ActiveValue::Set(Some("converted".to_string()));
				active.updated_at = ActiveValue::Set(crate::timestamp::Timestamp::now());
				active.update(db.conn()).await?;

				info!(
					"Converted reference sidecar to owned: {} {} {} for {}",
					kind.as_str(),
					variant.as_str(),
					format.as_str(),
					content_uuid
				);
			}
		}

		Ok(())
	}

	/// Record sidecar creation
	pub async fn record_sidecar(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
		size: u64,
		checksum: Option<String>,
	) -> Result<()> {
		self.record(
			library,
			content_uuid,
			kind,
			variant,
			format,
			size,
			checksum,
			None,
		)
		.await
	}

	/// Records a sidecar as ready. `recipe` is how this device made it, or `None` when
	/// that is not known and an earlier record must stay.
	#[allow(clippy::too_many_arguments)]
	async fn record(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		format: &SidecarFormat,
		size: u64,
		checksum: Option<String>,
		recipe: Option<SidecarRecipe>,
	) -> Result<()> {
		let db = library.db();
		let path = self
			.compute_path(&library.id(), content_uuid, kind, variant, format)
			.await?;

		// Before the row, so that a "ready" row is the last thing written.
		self.update_local_availability(
			library,
			content_uuid,
			kind,
			variant,
			true,
			Some(size),
			None,
			recipe,
		)
		.await?;

		// Upsert sidecar record
		let sidecar = sidecar::ActiveModel {
			uuid: ActiveValue::Set(Uuid::new_v4()),
			content_uuid: ActiveValue::Set(*content_uuid),
			kind: ActiveValue::Set(kind.as_str().to_string()),
			variant: ActiveValue::Set(variant.as_str().to_string()),
			format: ActiveValue::Set(format.as_str().to_string()),
			rel_path: ActiveValue::Set(path.relative_path.to_string_lossy().to_string()),
			size: ActiveValue::Set(size as i64),
			checksum: ActiveValue::Set(checksum.clone()),
			status: ActiveValue::Set("ready".to_string()),
			source: ActiveValue::Set(Some("sidecar_manager".to_string())),
			version: ActiveValue::Set(1),
			updated_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
			..Default::default()
		};

		// Use upsert to handle both insert and update cases
		let result = self.find_row(library, content_uuid, kind, variant).await?;

		if let Some(existing) = result {
			let mut active: sidecar::ActiveModel = existing.into();
			active.rel_path = ActiveValue::Set(path.relative_path.to_string_lossy().to_string());
			active.size = ActiveValue::Set(size as i64);
			active.checksum = ActiveValue::Set(checksum);
			active.status = ActiveValue::Set("ready".to_string());
			active.updated_at = ActiveValue::Set(crate::timestamp::Timestamp::now());
			active.update(db.conn()).await?;
		} else {
			sidecar.insert(db.conn()).await?;
		}

		// Emit ResourceChanged event for the sidecar
		// The resource manager will map sidecar → file automatically
		if let Some(row) = self.find_row(library, content_uuid, kind, variant).await? {
			let resource_manager = crate::domain::ResourceManager::new(
				Arc::new(db.conn().clone()),
				library.event_bus().clone(),
			);
			if let Err(e) = resource_manager
				.emit_resource_events("sidecar", vec![row.uuid])
				.await
			{
				warn!("Failed to emit resource events for sidecar creation: {}", e);
			}
		}

		Ok(())
	}

	async fn local_availability(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) -> Result<Option<sidecar_availability::Model>> {
		let device_uuid = self.context.device_manager.current_device().await.id;
		Ok(SidecarAvailability::find()
			.filter(sidecar_availability::Column::ContentUuid.eq(*content_uuid))
			.filter(sidecar_availability::Column::Kind.eq(kind.as_str()))
			.filter(sidecar_availability::Column::Variant.eq(variant.as_str()))
			.filter(sidecar_availability::Column::DeviceUuid.eq(device_uuid))
			.one(library.db().conn())
			.await?)
	}

	/// Update local device availability
	#[allow(clippy::too_many_arguments)]
	async fn update_local_availability(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
		has: bool,
		size: Option<u64>,
		checksum: Option<String>,
		recipe: Option<SidecarRecipe>,
	) -> Result<()> {
		let db = library.db();
		let recipe = match recipe {
			Some(recipe) => ActiveValue::Set(Some(recipe.to_string())),
			None if has => ActiveValue::NotSet,
			None => ActiveValue::Set(None),
		};

		// Try to update existing record
		let existing = self
			.local_availability(library, content_uuid, kind, variant)
			.await?;

		if let Some(existing) = existing {
			let mut active: sidecar_availability::ActiveModel = existing.into();
			active.has = ActiveValue::Set(has);
			active.size = ActiveValue::Set(size.map(|s| s as i64));
			active.checksum = ActiveValue::Set(checksum);
			active.last_seen_at = ActiveValue::Set(crate::timestamp::Timestamp::now());
			if recipe.is_set() {
				active.recipe = recipe;
			}
			active.update(db.conn()).await?;
		} else {
			let availability = sidecar_availability::ActiveModel {
				content_uuid: ActiveValue::Set(*content_uuid),
				kind: ActiveValue::Set(kind.as_str().to_string()),
				variant: ActiveValue::Set(variant.as_str().to_string()),
				device_uuid: ActiveValue::Set(
					self.context.device_manager.current_device().await.id,
				),
				has: ActiveValue::Set(has),
				size: ActiveValue::Set(size.map(|s| s as i64)),
				checksum: ActiveValue::Set(checksum),
				last_seen_at: ActiveValue::Set(crate::timestamp::Timestamp::now()),
				recipe,
				..Default::default()
			};
			availability.insert(db.conn()).await?;
		}

		Ok(())
	}

	/// Remove a sidecar
	pub async fn remove_sidecar(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		kind: &SidecarKind,
		variant: &SidecarVariant,
	) -> Result<()> {
		let db = library.db();

		// Delete from database
		Sidecar::delete_many()
			.filter(sidecar::Column::ContentUuid.eq(*content_uuid))
			.filter(sidecar::Column::Kind.eq(kind.as_str()))
			.filter(sidecar::Column::Variant.eq(variant.as_str()))
			.exec(db.conn())
			.await?;

		// Update availability
		self.update_local_availability(
			library,
			content_uuid,
			kind,
			variant,
			false,
			None,
			None,
			None,
		)
		.await?;

		Ok(())
	}

	/// Bootstrap scan sidecars directory and sync with database
	pub async fn bootstrap_scan(&self, library: &Library) -> Result<()> {
		info!("Starting bootstrap scan for library {}", library.id());

		let builder = self.get_path_builder(&library.id()).await?;
		let sidecars_dir = builder.sidecars_dir();
		let content_dir = sidecars_dir.join("content");

		if !content_dir.exists() {
			info!("No sidecars directory found, skipping bootstrap scan");
			return Ok(());
		}

		let mut scanned_count = 0;

		// Walk through the sharded directory structure
		let mut shard_dirs = tokio::fs::read_dir(&content_dir).await?;

		while let Some(h0_entry) = shard_dirs.next_entry().await? {
			if !h0_entry.file_type().await?.is_dir() {
				continue;
			}

			let mut h0_dirs = tokio::fs::read_dir(h0_entry.path()).await?;

			while let Some(h1_entry) = h0_dirs.next_entry().await? {
				if !h1_entry.file_type().await?.is_dir() {
					continue;
				}

				let mut content_dirs = tokio::fs::read_dir(h1_entry.path()).await?;

				while let Some(content_entry) = content_dirs.next_entry().await? {
					if !content_entry.file_type().await?.is_dir() {
						continue;
					}

					let content_uuid_str = content_entry.file_name();
					let content_uuid = match Uuid::parse_str(&content_uuid_str.to_string_lossy()) {
						Ok(uuid) => uuid,
						Err(_) => {
							warn!("Invalid content UUID directory: {:?}", content_uuid_str);
							continue;
						}
					};

					// Process all sidecars for this content
					if let Err(e) = self
						.scan_content_sidecars(library, &content_uuid, &content_entry.path())
						.await
					{
						error!("Failed to scan sidecars for {}: {}", content_uuid, e);
					} else {
						scanned_count += 1;
					}
				}
			}
		}

		info!(
			"Bootstrap scan completed: scanned {} content directories",
			scanned_count
		);

		Ok(())
	}

	/// Scan all sidecars for a specific content UUID
	async fn scan_content_sidecars(
		&self,
		library: &Library,
		content_uuid: &Uuid,
		content_path: &Path,
	) -> Result<()> {
		// Scan each sidecar kind directory
		for kind_str in ["thumbs", "proxies", "embeddings", "ocr", "transcript"] {
			let kind_path = content_path.join(kind_str);
			if !kind_path.exists() {
				continue;
			}

			let kind = match kind_str {
				"thumbs" => SidecarKind::Thumb,
				"proxies" => SidecarKind::Proxy,
				"embeddings" => SidecarKind::Embeddings,
				"ocr" => SidecarKind::Ocr,
				"transcript" => SidecarKind::Transcript,
				_ => continue,
			};

			let mut entries = tokio::fs::read_dir(&kind_path).await?;

			while let Some(entry) = entries.next_entry().await? {
				if !entry.file_type().await?.is_file() {
					continue;
				}

				let file_name = entry.file_name();
				let file_name_str = file_name.to_string_lossy();

				// Parse variant and format from filename
				if let Some((variant_str, format_str)) = file_name_str.rsplit_once('.') {
					let variant = SidecarVariant::new(variant_str);
					let format = match format_str.try_into() {
						Ok(f) => f,
						Err(_) => {
							warn!("Unknown sidecar format: {}", format_str);
							continue;
						}
					};

					// Get file metadata
					let metadata = entry.metadata().await?;
					let size = metadata.len();

					// Record in database
					self.record_sidecar(
						library,
						content_uuid,
						&kind,
						&variant,
						&format,
						size,
						None, // TODO: Compute checksum if needed
					)
					.await?;
				}
			}
		}

		Ok(())
	}

	/// Start watching the sidecars directory for changes
	pub async fn start_watcher(&self, library: &Library) -> Result<()> {
		// TODO: Implement filesystem watcher
		// This would integrate with the existing location_watcher service
		// to monitor changes in the sidecars directory
		warn!("Sidecar filesystem watcher not yet implemented");
		Ok(())
	}
}

/// Result of a sidecar request
#[derive(Debug, Clone)]
pub enum SidecarResult {
	/// Sidecar is ready with relative path
	Ready(PathBuf),
	/// Sidecar is being generated
	Pending,
	/// No job makes this sidecar for this content, so asking again changes nothing
	Unsupported,
}

/// Sidecar presence information
#[derive(Debug, Clone)]
pub struct SidecarPresence {
	/// Available locally
	pub local: bool,
	/// Local path if available
	pub path: Option<PathBuf>,
	/// Current status
	pub status: SidecarStatus,
	/// Remote devices that have this sidecar
	pub devices: Vec<Uuid>,
}
