//! Wingdrop actions and queries.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use specta::Type;
use uuid::Uuid;

use super::job::{RestOfDrop, WingdropSendJob};
use crate::context::CoreContext;
use crate::domain::addressing::WingPath;
use crate::infra::action::{error::ActionError, CoreAction, LibraryAction, ValidationResult};
use crate::infra::event::Event;
use crate::infra::job::{handle::JobReceipt, types::JobId};
use crate::infra::query::{CoreQuery, QueryError, QueryResult};
use crate::library::sharing::{self, ShareTarget};
use crate::service::network::{device::PairedPeer, NetworkingService};
use crate::service::wingdrop::{
	self,
	history::{WingdropHistoryFiles, WingdropHistoryPage},
	WingdropIncoming, WingdropOffer, WingdropOutgoing, WingdropStatus,
};
use crate::timestamp::Timestamp;

/// Input for sending files to a paired device
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropSendInput {
	/// The paired device that receives the files
	pub device_id: Uuid,
	/// Files and folders on this device
	pub paths: Vec<WingPath>,
}

/// The job that sends a drop. Its fields are those of a job receipt, which is
/// all that older clients read.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropSendOutput {
	pub id: JobId,
	pub job_name: String,
	pub drop_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WingdropSendAction {
	input: WingdropSendInput,
}

fn local_sources(paths: &[WingPath]) -> Result<Vec<PathBuf>, ActionError> {
	paths
		.iter()
		.map(|path| {
			path.as_local_path()
				.map(std::path::Path::to_path_buf)
				.ok_or_else(|| ActionError::Validation {
					field: "paths".to_string(),
					message: "Wingdrop sends files from this device only".to_string(),
				})
		})
		.collect()
}

impl LibraryAction for WingdropSendAction {
	type Input = WingdropSendInput;
	type Output = WingdropSendOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn validate(
		&self,
		library: &Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<ValidationResult, ActionError> {
		if self.input.paths.is_empty() {
			return Err(ActionError::Validation {
				field: "paths".to_string(),
				message: "Nothing to send".to_string(),
			});
		}
		for source in local_sources(&self.input.paths)? {
			if std::fs::symlink_metadata(&source).is_err() {
				return Err(ActionError::Validation {
					field: "paths".to_string(),
					message: format!("{} does not exist", source.display()),
				});
			}
		}
		if self.input.device_id == context.device_manager.device_id().unwrap_or_default() {
			return Err(ActionError::Validation {
				field: "device_id".to_string(),
				message: "Choose another device".to_string(),
			});
		}
		sharing::check_paths(
			&context,
			Some(library),
			&local_sources(&self.input.paths)?,
			ShareTarget::PairedDevice,
		)
		.await?;
		Ok(ValidationResult::Success { metadata: None })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		_context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let drop_id = Uuid::new_v4();
		let job = WingdropSendJob {
			drop_id,
			device_id: self.input.device_id,
			sources: local_sources(&self.input.paths)?,
			rest: None,
		};
		let JobReceipt { id, job_name } = library
			.jobs()
			.dispatch(job)
			.await
			.map_err(ActionError::Job)?
			.into();
		Ok(WingdropSendOutput {
			id,
			job_name,
			drop_id,
		})
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.send"
	}
}

/// Input for sending what an earlier drop did not deliver
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropRetryInput {
	/// A drop this device sent, from `network.wingdrop.history`
	pub drop_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropRetryOutput {
	pub job: JobReceipt,
	/// The new drop
	pub drop_id: Uuid,
	/// Files that did not arrive and are not on this device any more, so they
	/// are not sent. Only counted when some of the drop had arrived.
	pub gone_files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WingdropRetryAction {
	input: WingdropRetryInput,
}

impl LibraryAction for WingdropRetryAction {
	type Input = WingdropRetryInput;
	type Output = WingdropRetryOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		library: Arc<crate::library::Library>,
		context: Arc<CoreContext>,
	) -> Result<Self::Output, ActionError> {
		let continues = self.input.drop_id;
		let refuse = |message: &str| ActionError::Validation {
			field: "drop_id".to_string(),
			message: message.to_string(),
		};
		let checked = context.clone();
		let (missing, gone_files) = tokio::task::spawn_blocking(move || {
			let mut missing = context.wingdrop.history.missing(continues)?;
			let mut gone = 0;
			if let Some(only) = &mut missing.only {
				let before = only.len();
				only.retain(|file| std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file()));
				gone = (before - only.len()) as u64;
			}
			// A source that is gone would fail the others.
			missing
				.sources
				.retain(|source| std::fs::symlink_metadata(source).is_ok());
			Some((missing, gone))
		})
		.await
		.map_err(|e| ActionError::Internal(e.to_string()))?
		.ok_or_else(|| refuse("This drop has nothing left to send"))?;
		if missing.sources.is_empty() || missing.only.as_ref().is_some_and(Vec::is_empty) {
			return Err(refuse("The files are not on this device any more"));
		}
		sharing::check_paths(
			&checked,
			Some(&library),
			&missing.sources,
			ShareTarget::PairedDevice,
		)
		.await?;
		let drop_id = Uuid::new_v4();
		let job = library
			.jobs()
			.dispatch(WingdropSendJob {
				drop_id,
				device_id: missing.device_id,
				sources: missing.sources,
				rest: Some(RestOfDrop {
					continues,
					only: missing.only,
				}),
			})
			.await
			.map_err(ActionError::Job)?;
		Ok(WingdropRetryOutput {
			job: job.into(),
			drop_id,
			gone_files,
		})
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.retry"
	}
}

/// Input for answering an offer
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropRespondInput {
	pub drop_id: Uuid,
	pub accept: bool,
	/// The folder on the receiving device that gets the files of this drop,
	/// instead of the usual one. A folder that does not exist is created.
	#[serde(default)]
	pub destination: Option<PathBuf>,
}

/// Where accepted items will land, in offer order
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropRespondOutput {
	pub destinations: Vec<String>,
}

pub struct WingdropRespondAction {
	input: WingdropRespondInput,
}

impl CoreAction for WingdropRespondAction {
	type Input = WingdropRespondInput;
	type Output = WingdropRespondOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let drop_id = self.input.drop_id;
		let state = context.wingdrop.clone();
		if !self.input.accept {
			let sender = state
				.decline(drop_id)
				.map_err(|e| ActionError::Internal(e.to_string()))?;
			wingdrop::emit_status(&context.events, drop_id, WingdropStatus::Declined);
			// Declined here whether the sender hears it or not; its offer
			// expires on its side too.
			tokio::spawn(async move {
				if let Err(error) =
					wingdrop::send_decision(&context, sender, drop_id, false, Vec::new()).await
				{
					tracing::warn!(%drop_id, %error, "Could not tell the sender a Wingdrop was declined");
				}
			});
			return Ok(WingdropRespondOutput {
				destinations: Vec::new(),
			});
		}

		let config = crate::config::AppConfig::load_from(&context.data_dir)
			.map_err(|e| ActionError::Internal(format!("Could not read the settings: {e}")))?;
		let chosen = self.input.destination;
		let usual =
			wingdrop::destination_root(config.wingdrop.destination.as_deref(), &context.data_dir);
		let (sender, paths) = tokio::task::spawn_blocking(move || match chosen {
			Some(folder) => state.accept_into(drop_id, &folder),
			None => state.accept(drop_id, &usual),
		})
		.await
		.map_err(|e| ActionError::Internal(e.to_string()))?
		.map_err(|e| ActionError::Internal(e.to_string()))?;
		// Before the sender knows, as a small drop completes right after.
		wingdrop::emit_status(&context.events, drop_id, WingdropStatus::Accepted);
		wingdrop::confirm_accepted(&context, sender, drop_id, &paths, &[])
			.await
			.map_err(|e| {
				ActionError::Internal(format!("Could not answer the sending device: {e}"))
			})?;
		Ok(WingdropRespondOutput {
			destinations: paths
				.iter()
				.map(|p| p.to_string_lossy().into_owned())
				.collect(),
		})
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.respond"
	}
}

/// Input for stopping a drop this device receives
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropCancelInput {
	pub drop_id: Uuid,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropCancelOutput {
	pub cancelled: bool,
}

pub struct WingdropCancelAction {
	input: WingdropCancelInput,
}

impl CoreAction for WingdropCancelAction {
	type Input = WingdropCancelInput;
	type Output = WingdropCancelOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let drop_id = self.input.drop_id;
		let Some(sender) = context.wingdrop.incoming_sender(drop_id) else {
			return Ok(WingdropCancelOutput { cancelled: false });
		};
		let reason = Some(wingdrop::CANCELLED_BY_RECEIVER.to_string());
		let cancelled = wingdrop::cancel(&context, drop_id, reason.clone()).await;
		if cancelled {
			wingdrop::notify_cancelled(&context, sender, drop_id, reason);
		}
		Ok(WingdropCancelOutput { cancelled })
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.cancel"
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropPendingInput;

/// Offers waiting for an answer, oldest first
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropPendingQuery;

impl CoreQuery for WingdropPendingQuery {
	type Input = WingdropPendingInput;
	type Output = Vec<WingdropOffer>;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(context.wingdrop.pending_offers())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropIncomingInput;

/// Drops waiting or arriving, then the last ones that ended, newest first.
/// For clients that were not listening when the events were sent.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropIncomingQuery;

impl CoreQuery for WingdropIncomingQuery {
	type Input = WingdropIncomingInput;
	type Output = Vec<WingdropIncoming>;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(context.wingdrop.incoming_drops())
	}
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropOutgoingInput;

/// Drops this device is sending, then the last ones that ended, newest first.
/// They are kept in memory, so a restart clears them.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropOutgoingQuery;

impl CoreQuery for WingdropOutgoingQuery {
	type Input = WingdropOutgoingInput;
	type Output = Vec<WingdropOutgoing>;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		Ok(context.wingdrop.outgoing_drops())
	}
}

/// Which drops that ended to show, newest first
#[derive(Debug, Clone, Default, Serialize, Deserialize, Type)]
pub struct WingdropHistoryInput {
	/// Only drops from and to this device
	#[serde(default)]
	pub device_id: Option<Uuid>,
	/// `next` of the page before
	#[serde(default)]
	pub before: Option<Timestamp>,
	/// Entries per page, 50 by default and 500 at most
	#[serde(default)]
	pub limit: Option<u32>,
}

/// The drops of this device that ended, also before a restart. They stay on
/// this device.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropHistoryQuery {
	input: WingdropHistoryInput,
}

/// Runs what reads the history, which looks at the disk.
async fn read_history<T: Send + 'static>(
	context: Arc<CoreContext>,
	read: impl FnOnce(&wingdrop::history::History) -> T + Send + 'static,
) -> QueryResult<T> {
	tokio::task::spawn_blocking(move || read(&context.wingdrop.history))
		.await
		.map_err(|e| QueryError::Internal(e.to_string()))
}

impl CoreQuery for WingdropHistoryQuery {
	type Input = WingdropHistoryInput;
	type Output = WingdropHistoryPage;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let WingdropHistoryInput {
			device_id,
			before,
			limit,
		} = self.input;
		let limit = limit.unwrap_or(50) as usize;
		read_history(context, move |history| {
			history.page(device_id, before, limit)
		})
		.await
	}
}

/// Which files of a drop that ended to show
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropHistoryFilesInput {
	pub drop_id: Uuid,
	/// Only the files that arrived, or only those that did not
	#[serde(default)]
	pub arrived: Option<bool>,
	#[serde(default)]
	pub offset: Option<u32>,
	/// Files per page, 100 by default and 1000 at most
	#[serde(default)]
	pub limit: Option<u32>,
}

/// The files of a drop that ended, and whether each one arrived
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropHistoryFilesQuery {
	input: WingdropHistoryFilesInput,
}

impl CoreQuery for WingdropHistoryFilesQuery {
	type Input = WingdropHistoryFilesInput;
	type Output = WingdropHistoryFiles;

	fn from_input(input: Self::Input) -> QueryResult<Self> {
		Ok(Self { input })
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let WingdropHistoryFilesInput {
			drop_id,
			arrived,
			offset,
			limit,
		} = self.input;
		let (offset, limit) = (offset.unwrap_or(0), limit.unwrap_or(100));
		read_history(context, move |history| {
			history.files(drop_id, arrived, offset as usize, limit as usize)
		})
		.await?
		.ok_or_else(|| QueryError::InvalidInput("This drop is not in the history".to_string()))
	}
}

/// Input for forgetting drops that ended
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropClearHistoryInput {
	/// Only this drop, instead of all
	#[serde(default)]
	pub drop_id: Option<Uuid>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropClearHistoryOutput {
	pub removed: u64,
}

/// Forgets drops that ended. The files of a drop stay where they are.
pub struct WingdropClearHistoryAction {
	input: WingdropClearHistoryInput,
}

impl CoreAction for WingdropClearHistoryAction {
	type Input = WingdropClearHistoryInput;
	type Output = WingdropClearHistoryOutput;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let (state, drop_id) = (context.wingdrop.clone(), self.input.drop_id);
		let removed = tokio::task::spawn_blocking(move || state.clear_history(drop_id))
			.await
			.map_err(|e| ActionError::Internal(e.to_string()))?;
		if removed > 0 {
			context
				.events
				.emit(Event::WingdropHistoryCleared { drop_id });
		}
		Ok(WingdropClearHistoryOutput { removed })
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.clear_history"
	}
}

/// A paired device and whether its offers skip the prompt
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropPeer {
	pub device_id: Uuid,
	pub device_name: String,
	pub is_connected: bool,
	/// Whether offers of this device are accepted without asking
	pub auto_accept: bool,
	pub auto_accept_since: Option<crate::timestamp::Timestamp>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropPeersInput;

/// Every paired device, by name
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropPeersQuery;

impl CoreQuery for WingdropPeersQuery {
	type Input = WingdropPeersInput;
	type Output = Vec<WingdropPeer>;

	fn from_input(_input: Self::Input) -> QueryResult<Self> {
		Ok(Self)
	}

	async fn execute(
		self,
		context: Arc<CoreContext>,
		_session: crate::infra::api::SessionContext,
	) -> QueryResult<Self::Output> {
		let Some(networking) = context.get_networking().await else {
			return Ok(Vec::new());
		};
		let paired = networking.device_registry().read().await.paired_peers();
		let mut peers = Vec::with_capacity(paired.len());
		for peer in paired {
			let auto_accept_since = context
				.wingdrop
				.trust
				.read(&context.key_manager)
				.await
				.map_err(|e| QueryError::Internal(format!("Could not read the trust list: {e}")))?
				.since(&peer);
			peers.push(describe_peer(&networking, peer, auto_accept_since).await);
		}
		Ok(peers)
	}
}

async fn describe_peer(
	networking: &NetworkingService,
	peer: PairedPeer,
	auto_accept_since: Option<crate::timestamp::Timestamp>,
) -> WingdropPeer {
	let is_connected = networking
		.device_registry()
		.read()
		.await
		.is_connected(peer.device_id);
	WingdropPeer {
		device_id: peer.device_id,
		device_name: peer.device_name,
		is_connected,
		auto_accept: auto_accept_since.is_some(),
		auto_accept_since,
	}
}

/// Input for choosing whether a device has to ask
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct WingdropTrustInput {
	/// A paired device
	pub device_id: Uuid,
	/// `true` saves everything it sends without asking
	pub auto_accept: bool,
}

/// Lets a paired device send files without a prompt, or makes it ask again.
/// The choice belongs to this device and ends with the pairing.
pub struct WingdropTrustAction {
	input: WingdropTrustInput,
}

impl CoreAction for WingdropTrustAction {
	type Input = WingdropTrustInput;
	type Output = WingdropPeer;

	fn from_input(input: Self::Input) -> Result<Self, String> {
		Ok(Self { input })
	}

	async fn execute(self, context: Arc<CoreContext>) -> Result<Self::Output, ActionError> {
		let WingdropTrustInput {
			device_id,
			auto_accept,
		} = self.input;
		let networking = context
			.get_networking()
			.await
			.ok_or_else(|| ActionError::Internal("Networking is not running".to_string()))?;
		let find = || async {
			networking
				.device_registry()
				.read()
				.await
				.paired_peer(device_id)
		};
		let not_paired = || ActionError::Validation {
			field: "device_id".to_string(),
			message: "This device is not paired".to_string(),
		};
		let peer = find().await.ok_or_else(not_paired)?;
		let since = context
			.wingdrop
			.trust
			.set(&context.key_manager, &peer, auto_accept)
			.await
			.map_err(|e| ActionError::Internal(format!("Could not store the choice: {e}")))?;
		if find().await.is_none() {
			// Unpaired meanwhile, maybe after its grant was looked for.
			wingdrop::forget_device(&context, device_id).await;
			return Err(not_paired());
		}
		if !auto_accept {
			// Nobody agreed to what still arrives under that trust.
			let reason = Some(wingdrop::CANCELLED_BY_RECEIVER.to_string());
			for drop_id in context.wingdrop.auto_accepted(device_id) {
				if wingdrop::cancel(&context, drop_id, reason.clone()).await {
					wingdrop::notify_cancelled(&context, device_id, drop_id, reason.clone());
				}
			}
		}
		tracing::info!(%device_id, auto_accept, "Changed whether a device may skip the Wingdrop prompt");
		context.events.emit(Event::WingdropTrustChanged {
			device_id,
			auto_accept,
		});
		Ok(describe_peer(&networking, peer, since).await)
	}

	fn action_kind(&self) -> &'static str {
		"network.wingdrop.trust"
	}
}

crate::register_library_action!(WingdropSendAction, "network.wingdrop.send");
crate::register_library_action!(WingdropRetryAction, "network.wingdrop.retry");
crate::register_core_action!(WingdropRespondAction, "network.wingdrop.respond");
crate::register_core_action!(WingdropCancelAction, "network.wingdrop.cancel");
crate::register_core_query!(WingdropPendingQuery, "network.wingdrop.pending");
crate::register_core_query!(WingdropIncomingQuery, "network.wingdrop.incoming");
crate::register_core_query!(WingdropOutgoingQuery, "network.wingdrop.outgoing");
crate::register_core_query!(WingdropHistoryQuery, "network.wingdrop.history");
crate::register_core_query!(WingdropHistoryFilesQuery, "network.wingdrop.history_files");
crate::register_core_action!(WingdropClearHistoryAction, "network.wingdrop.clear_history");
crate::register_core_query!(WingdropPeersQuery, "network.wingdrop.peers");
crate::register_core_action!(WingdropTrustAction, "network.wingdrop.trust");
