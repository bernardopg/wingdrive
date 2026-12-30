//! The job that sends a Wingdrop: offer, wait for the answer, push the files.
//!
//! Once accepted, a drop outlives a lost connection, a pause and a restart of
//! either device. The job then asks the receiver where each file stopped and
//! sends the rest, see `service::wingdrop::resume`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::context::CoreContext;
use crate::domain::addressing::WingPath;
use crate::infra::event::Event;
use crate::infra::job::{generic_progress::GenericProgress, lifecycle::Lifecycle, prelude::*};
use crate::library::sharing::{self, ShareTarget, SharingDenied};
use crate::ops::files::copy::strategy::{push_file_to_device, ReceiverRefused, SourceUnreadable};
use crate::service::network::core::NetworkEvent;
use crate::service::network::protocol::file_transfer::TransferErrorType;
use crate::service::wingdrop::{
	self,
	history::{SentDrop, WingdropHistoryFile, WingdropResult},
	resume::{digest_before, PAUSED_TTL},
	SendError, WingdropCause, WingdropDecision, WingdropItem, WingdropMessage, WingdropOffer,
	WingdropOutgoing, WingdropOutgoingState, OFFER_TTL,
};
use crate::timestamp::Timestamp;

/// How long past its own deadline a receiver may take to say that time is up.
const ANSWER_GRACE: Duration = Duration::from_secs(15);

/// The longest a receiver may keep this device waiting for an answer.
const MAX_TIME_TO_ANSWER: Duration = Duration::from_secs(60 * 60);

/// How long to wait for the receiver's cancel after it refused a file.
const STOP_GRACE: Duration = Duration::from_secs(1);

/// Waits between attempts to reach a receiver that is gone. The last one
/// repeats; a new connection ends any of them.
const RETRY_WAITS: [Duration; 5] = [
	Duration::from_secs(2),
	Duration::from_secs(5),
	Duration::from_secs(10),
	Duration::from_secs(30),
	Duration::from_secs(60),
];

/// How long an attempt may go on once the receiver connected by itself.
const ANSWER_AFTER_RETURN: Duration = Duration::from_secs(3);

/// How often a file may break off without getting any further, while the
/// receiver answers.
const MAX_FUTILE_ATTEMPTS: usize = 5;

/// How often a finished file is written to the job's saved state.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// Sends `sources` to the paired device `device_id` once it accepts them.
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct WingdropSendJob {
	pub drop_id: Uuid,
	pub device_id: Uuid,
	pub sources: Vec<PathBuf>,
	/// Set when it sends what an earlier drop did not deliver
	#[serde(default)]
	pub rest: Option<RestOfDrop>,
}

/// The part of a drop that ended early and is sent once more.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RestOfDrop {
	pub continues: Uuid,
	/// The files below the sources to send, `None` for all of them
	pub only: Option<Vec<PathBuf>>,
}

impl Job for WingdropSendJob {
	const NAME: &'static str = "wingdrop_send";
	const RESUMABLE: bool = true;
	const DESCRIPTION: Option<&'static str> = Some("Send files to a paired device");
}

impl crate::infra::job::traits::DynJob for WingdropSendJob {
	fn job_name(&self) -> &'static str {
		Self::NAME
	}
}

/// A top-level item with the files to push and the folders that stay empty.
#[derive(Debug, PartialEq)]
struct PlannedItem {
	/// The file or folder on this device
	source: PathBuf,
	item: WingdropItem,
	files: Vec<PlannedFile>,
	empty_dirs: Vec<PathBuf>,
}

#[derive(Debug, PartialEq)]
struct PlannedFile {
	/// The file on this device
	local: PathBuf,
	/// Its path inside the item; empty for a single file
	relative: PathBuf,
	size: u64,
	modified: Option<SystemTime>,
}

impl PlannedFile {
	fn new(local: PathBuf, relative: PathBuf, meta: &std::fs::Metadata) -> Self {
		Self {
			local,
			relative,
			size: meta.len(),
			modified: meta.modified().ok(),
		}
	}

	/// Whether the file is still the one that was planned.
	fn is_unchanged(&self) -> std::io::Result<bool> {
		let meta = std::fs::symlink_metadata(&self.local)?;
		Ok(meta.is_file() && meta.len() == self.size && meta.modified().ok() == self.modified)
	}
}

/// What identifies the files of a plan, their names, sizes and modification
/// times. A drop only continues with the files it was offered with.
fn fingerprint(planned: &[PlannedItem]) -> String {
	let mut hasher = blake3::Hasher::new();
	let mut add = |field: &[u8]| {
		hasher.update(&(field.len() as u64).to_le_bytes());
		hasher.update(field);
	};
	for item in planned {
		add(item.item.name.as_bytes());
		add(&item.item.file_count.to_le_bytes());
		for file in &item.files {
			let modified = file
				.modified
				.and_then(|at| at.duration_since(SystemTime::UNIX_EPOCH).ok())
				.map_or(0, |since| since.as_nanos());
			add(file.relative.as_os_str().as_encoded_bytes());
			add(&file.size.to_le_bytes());
			add(&modified.to_le_bytes());
		}
	}
	hasher.finalize().to_hex().to_string()
}

/// What the job needs to continue after a pause or a restart.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Saved {
	receiver: String,
	fingerprint: String,
	offered_at: Timestamp,
	/// Whether the receiver answers `Resume`
	can_resume: bool,
	/// Where the items go, once accepted
	destinations: Option<Vec<String>>,
	/// Files the receiver confirmed, counted in the order of the plan
	done: usize,
	/// When the receiver was last heard of
	last_contact: Timestamp,
}

fn since(at: Timestamp) -> Duration {
	Duration::try_from(Timestamp::now() - at).unwrap_or_default()
}

/// A path inside an item as every system reads it.
fn portable(relative: &Path) -> String {
	relative
		.components()
		.map(|part| part.as_os_str().to_string_lossy())
		.collect::<Vec<_>>()
		.join("/")
}

/// Where a file goes on the receiver, which may run another system: joining
/// with this system's separator would only be right by luck.
fn target_path(destination: &str, relative: &Path) -> String {
	if relative.as_os_str().is_empty() {
		return destination.to_string();
	}
	format!(
		"{}/{}",
		destination.trim_end_matches('/'),
		portable(relative)
	)
}

/// Walks the sources without following links; links and special files are
/// skipped, as other devices may not be able to recreate them.
fn plan(sources: &[PathBuf]) -> std::io::Result<Vec<PlannedItem>> {
	let mut items = Vec::new();
	for source in sources {
		let name = source
			.file_name()
			.ok_or_else(|| std::io::Error::other(format!("Cannot send {}", source.display())))?
			.to_string_lossy()
			.into_owned();
		let meta = std::fs::symlink_metadata(source)?;
		if meta.is_file() {
			items.push(PlannedItem {
				source: source.clone(),
				item: WingdropItem {
					name,
					is_dir: false,
					size: meta.len(),
					file_count: 1,
				},
				files: vec![PlannedFile::new(source.clone(), PathBuf::new(), &meta)],
				empty_dirs: Vec::new(),
			});
		} else if meta.is_dir() {
			let mut files = Vec::new();
			let mut empty_dirs = Vec::new();
			let mut size = 0;
			let mut stack = vec![PathBuf::new()];
			while let Some(relative) = stack.pop() {
				let mut children: Vec<_> =
					std::fs::read_dir(source.join(&relative))?.collect::<Result<_, _>>()?;
				children.sort_by_key(|entry| entry.file_name());
				if children.is_empty() && !relative.as_os_str().is_empty() {
					empty_dirs.push(relative.clone());
				}
				for child in children {
					let child_relative = relative.join(child.file_name());
					let child_meta = std::fs::symlink_metadata(child.path())?;
					if child_meta.is_dir() {
						stack.push(child_relative);
					} else if child_meta.is_file() {
						size += child_meta.len();
						files.push(PlannedFile::new(child.path(), child_relative, &child_meta));
					}
				}
			}
			items.push(PlannedItem {
				source: source.clone(),
				item: WingdropItem {
					name,
					is_dir: true,
					size,
					file_count: files.len() as u64,
				},
				files,
				empty_dirs,
			});
		}
	}
	Ok(items)
}

/// Leaves only the files in `only`, and the items that still have one.
fn keep_only(planned: &mut Vec<PlannedItem>, only: &[PathBuf]) {
	let only: HashSet<&Path> = only.iter().map(PathBuf::as_path).collect();
	for planned in planned.iter_mut() {
		planned
			.files
			.retain(|file| only.contains(file.local.as_path()));
		planned.item.file_count = planned.files.len() as u64;
		planned.item.size = planned.files.iter().map(|file| file.size).sum();
	}
	planned.retain(|planned| !planned.files.is_empty());
}

/// The files of a plan as the history names them, in the order they are sent.
fn history_files(planned: &[PlannedItem]) -> Vec<WingdropHistoryFile> {
	planned
		.iter()
		.flat_map(|item| {
			item.files.iter().map(|file| WingdropHistoryFile {
				name: target_path(&item.item.name, &file.relative),
				path: file.local.to_string_lossy().into_owned(),
				size: file.size,
				arrived: false,
				exists: false,
			})
		})
		.collect()
}

/// A drop on its way. Clients read its state from here, and the receiver hears
/// how it ended unless it already knows.
struct Sending {
	context: Arc<CoreContext>,
	device_id: Uuid,
	drop_id: Uuid,
	/// Whether the receiver still counts on this drop
	receiver_waits: bool,
	/// Whether both devices can continue it later
	resumable: bool,
	/// Says why the job was interrupted. `None` when nothing of it runs.
	life: Option<Arc<Lifecycle>>,
	/// What the history lists, and how many of these the receiver confirmed
	files: Vec<WingdropHistoryFile>,
	delivered: usize,
}

/// Why a message got no useful answer in the end.
enum Unanswered {
	Rejected(String, WingdropCause),
	/// Out of reach for too long
	GaveUp(String),
	Interrupted(JobError),
	/// The receiver stopped the drop meanwhile
	Stopped(Option<String>),
}

impl Sending {
	fn update(&self, change: impl FnOnce(&mut WingdropOutgoing)) {
		if let Some(drop) = self.context.wingdrop.update_outgoing(self.drop_id, change) {
			let ended = !drop.state.is_active();
			if ended {
				self.remember(&drop);
			}
			self.context
				.events
				.emit(Event::WingdropSendUpdated { drop });
			if ended {
				// How the last drop ended is part of the device's state.
				self.context.events.emit(Event::PairedDevicesChanged {
					device_id: Some(self.device_id),
				});
			}
		}
	}

	/// Writes down how the drop ended.
	fn remember(&self, drop: &WingdropOutgoing) {
		let arrived = match (drop.state, drop.cause) {
			(WingdropOutgoingState::Completed, _) | (_, Some(WingdropCause::Unconfirmed)) => {
				self.files.len()
			}
			// A receiver that cannot continue a drop removes all of it.
			(_, Some(cause)) if self.resumable && cause.keeps_arrived() => self.delivered,
			_ => 0,
		};
		self.context
			.wingdrop
			.history
			.sent(drop, &self.files, arrived);
	}

	/// Ends the drop. `error` is the text of the failed job, `tell` what the
	/// receiver hears when it still counts on the drop.
	fn end(
		&mut self,
		state: WingdropOutgoingState,
		cause: WingdropCause,
		reason: Option<String>,
		tell: Option<&str>,
		error: String,
	) -> JobError {
		self.update(|drop| {
			drop.state = state;
			drop.cause = Some(cause);
			drop.reason = reason;
		});
		if let Some(tell) = tell {
			self.tell(tell);
		}
		self.receiver_waits = false;
		JobError::execution(error)
	}

	/// Ends the drop because the receiver did.
	fn stopped_by_receiver(&mut self, reason: Option<String>, receiver: &str) -> JobError {
		let cause = reason
			.as_deref()
			.map_or(WingdropCause::ReceiverCancelled, WingdropCause::of);
		let (state, error) = match cause {
			WingdropCause::NoAnswer => (
				WingdropOutgoingState::Expired,
				format!("{receiver} did not answer in time"),
			),
			WingdropCause::ReceiverCancelled => (
				WingdropOutgoingState::Cancelled,
				format!("{receiver} cancelled the drop"),
			),
			_ => (
				WingdropOutgoingState::Failed,
				reason
					.clone()
					.unwrap_or_else(|| format!("{receiver} cancelled the drop")),
			),
		};
		self.end(state, cause, reason, None, error)
	}

	/// Ends the drop because of the answer to a message, or the lack of one.
	fn unanswered(&mut self, why: Unanswered, receiver: &str) -> JobError {
		match why {
			Unanswered::Interrupted(error) => error,
			Unanswered::Stopped(reason) => self.stopped_by_receiver(reason, receiver),
			Unanswered::Rejected(reason, _) if reason == wingdrop::DECLINED => {
				self.declined(receiver)
			}
			Unanswered::Rejected(
				reason,
				WingdropCause::ReceiverCancelled | WingdropCause::NoAnswer,
			) => self.stopped_by_receiver(Some(reason), receiver),
			Unanswered::Rejected(reason, cause) => {
				let error = format!("{receiver} does not take the files: {reason}");
				self.end(
					WingdropOutgoingState::Failed,
					cause,
					Some(reason),
					None,
					error,
				)
			}
			Unanswered::GaveUp(reason) => {
				let error = format!("{receiver} did not come back: {reason}");
				self.end(
					WingdropOutgoingState::Failed,
					WingdropCause::Unreachable,
					Some(reason),
					Some("The connection was lost"),
					error,
				)
			}
		}
	}

	fn declined(&mut self, receiver: &str) -> JobError {
		self.update(|drop| drop.state = WingdropOutgoingState::Declined);
		self.receiver_waits = false;
		JobError::execution(format!("{receiver} declined the files"))
	}

	/// Ends the drop because its files are not the offered ones any more.
	fn source_changed(&mut self, detail: Option<String>) -> JobError {
		self.end(
			WingdropOutgoingState::Failed,
			WingdropCause::SourceChanged,
			detail.clone(),
			Some(wingdrop::SOURCE_CHANGED),
			detail.unwrap_or_else(|| wingdrop::SOURCE_CHANGED.to_string()),
		)
	}

	/// Sends `message`, trying again while the receiver is out of reach, for
	/// `patience` at most.
	async fn reach(
		&mut self,
		ctx: &JobContext<'_>,
		stopped: &wingdrop::StopSignal,
		receiver: &str,
		message: WingdropMessage,
		patience: Duration,
	) -> Result<WingdropMessage, Unanswered> {
		let started = Instant::now();
		let mut waits = RETRY_WAITS.iter();
		let mut wait = RETRY_WAITS[0];
		let mut announced = false;
		loop {
			let answer = wingdrop::send_message(&self.context, self.device_id, message.clone());
			tokio::pin!(answer);
			let answer = tokio::select! {
				answer = &mut answer => answer,
				// A receiver that restarted calls first, and this attempt may
				// still wait for its old address.
				_ = connected(&self.context, self.device_id) => {
					match tokio::time::timeout(ANSWER_AFTER_RETURN, &mut answer).await {
						Ok(answer) => answer,
						Err(_) => continue,
					}
				}
			};
			let reason = match answer {
				Ok(reply) => {
					self.set_paused(false);
					return Ok(reply);
				}
				Err(SendError::Rejected(reason, cause)) => {
					return Err(Unanswered::Rejected(reason, cause))
				}
				Err(SendError::Unreachable(reason)) => reason,
			};
			if started.elapsed() >= patience {
				return Err(Unanswered::GaveUp(reason));
			}
			self.set_paused(true);
			if !announced {
				announced = true;
				ctx.log(format!("Waiting for {receiver} to come back: {reason}"));
				ctx.progress(Progress::Generic(GenericProgress::new(
					0.0,
					"Waiting",
					format!("Waiting for {receiver} to come back"),
				)));
			}
			wait = waits.next().copied().unwrap_or(wait);
			let back = connected(&self.context, self.device_id);
			tokio::pin!(back);
			let until = Instant::now() + wait;
			while Instant::now() < until {
				if let Some(reason) = stopped.get() {
					return Err(Unanswered::Stopped(reason.clone()));
				}
				ctx.check_interrupt()
					.await
					.map_err(Unanswered::Interrupted)?;
				tokio::select! {
					_ = &mut back => break,
					_ = tokio::time::sleep(Duration::from_millis(250)) => {}
				}
			}
		}
	}

	/// Shows an offer that arrived as waiting. Returns until when, where the
	/// items go when it was accepted before, and whether the receiver can
	/// continue a drop.
	fn waiting(&self, reply: &WingdropMessage) -> (Instant, Option<Vec<String>>, bool) {
		let (secs, can_resume, known) = match reply {
			WingdropMessage::OfferReceived {
				expires_in_secs,
				can_resume,
				destinations,
				..
			} => (*expires_in_secs, *can_resume, destinations.clone()),
			_ => (None, false, None),
		};
		let time_to_answer = secs.map_or(OFFER_TTL, |secs| {
			Duration::from_secs(secs).min(MAX_TIME_TO_ANSWER)
		});
		self.update(|drop| {
			drop.state = WingdropOutgoingState::Waiting;
			drop.expires_at = Some(
				Timestamp::now() + ::time::Duration::try_from(time_to_answer).unwrap_or_default(),
			);
		});
		(
			Instant::now() + time_to_answer + ANSWER_GRACE,
			known,
			can_resume,
		)
	}

	/// Shows an accepted drop as waiting for the other device, or as moving
	/// again.
	fn set_paused(&self, paused: bool) {
		let (from, to) = if paused {
			(
				WingdropOutgoingState::Sending,
				WingdropOutgoingState::Paused,
			)
		} else {
			(
				WingdropOutgoingState::Paused,
				WingdropOutgoingState::Sending,
			)
		};
		// Looked at first, as every update tells the clients.
		if self.context.wingdrop.outgoing_state(self.drop_id) == Some(from) {
			self.update(|drop| drop.state = to);
		}
	}

	fn tell(&self, reason: &str) {
		wingdrop::notify_cancelled(
			&self.context,
			self.device_id,
			self.drop_id,
			Some(reason.to_string()),
		);
	}
}

/// Runs for every ending, as a cancelled job's future is dropped, not resumed.
impl Drop for Sending {
	fn drop(&mut self) {
		// Asked whether it matters or not: a cancelled job that asked has ended its drop, and
		// nobody ends it once more.
		let interruption = self.life.as_ref().and_then(|life| life.interruption());
		// The files are kept there, and the job may still continue.
		if self.resumable && interruption == Some(Interruption::Pause) {
			self.context.wingdrop.pause_outgoing(self.drop_id);
			self.update(|drop| drop.state = WingdropOutgoingState::Paused);
			return;
		}
		self.context.wingdrop.forget_outgoing(self.drop_id);
		// Does nothing when the drop has ended.
		self.update(|drop| {
			drop.state = WingdropOutgoingState::Cancelled;
			drop.cause = Some(WingdropCause::SenderCancelled);
		});
		if self.receiver_waits {
			self.tell(wingdrop::CANCELLED_BY_SENDER);
		}
	}
}

fn human_bytes(bytes: u64) -> String {
	const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
	let mut value = bytes as f64;
	let mut unit = 0;
	while value >= 1024.0 && unit < UNITS.len() - 1 {
		value /= 1024.0;
		unit += 1;
	}
	if unit == 0 {
		format!("{bytes} B")
	} else {
		format!("{value:.1} {}", UNITS[unit])
	}
}

#[async_trait::async_trait]
impl JobHandler for WingdropSendJob {
	type Output = JobOutput;

	async fn run(&mut self, ctx: JobContext<'_>) -> JobResult<Self::Output> {
		let context = ctx.library().core_context().clone();
		// Only there when the drop was offered before a pause or a restart.
		let saved: Option<Saved> = ctx.load_state().await.unwrap_or_default();
		let receiver = match &saved {
			Some(saved) => saved.receiver.clone(),
			None => wingdrop::device_name(&context, self.device_id).await,
		};
		context.wingdrop.track_outgoing(WingdropOutgoing {
			drop_id: self.drop_id,
			job_id: ctx.id().0,
			device_id: self.device_id,
			device_name: receiver.clone(),
			state: WingdropOutgoingState::Offering,
			cause: None,
			reason: None,
			file_count: 0,
			total_bytes: 0,
			sent_bytes: 0,
			expires_at: None,
			started_at: saved
				.as_ref()
				.map_or_else(Timestamp::now, |saved| saved.offered_at),
		});
		let mut sending = Sending {
			context: context.clone(),
			device_id: self.device_id,
			drop_id: self.drop_id,
			receiver_waits: saved.is_some(),
			resumable: saved.as_ref().is_some_and(|saved| saved.can_resume),
			life: Some(Arc::clone(&ctx.life)),
			files: Vec::new(),
			delivered: saved.as_ref().map_or(0, |saved| saved.done),
		};
		if saved.is_some() && !sending.resumable {
			let error = format!(
				"The drop was interrupted, and {receiver} runs a version that cannot continue it"
			);
			return Err(sending.end(
				WingdropOutgoingState::Failed,
				WingdropCause::TransferFailed,
				Some(error.clone()),
				Some("The connection was lost"),
				error,
			));
		}

		// Before the offer, which already carries the names. A resumed job did not
		// pass through the action, and the policy can have changed since.
		if let Err(denied) = sharing::check_paths(
			&context,
			Some(ctx.library()),
			&self.sources,
			ShareTarget::PairedDevice,
		)
		.await
		{
			let error = denied.to_string();
			return Err(sending.end(
				WingdropOutgoingState::Failed,
				WingdropCause::TransferFailed,
				Some(error.clone()),
				Some("The sender does not share these files any more"),
				error,
			));
		}

		let (sources, rest) = (self.sources.clone(), self.rest.clone());
		let planned = tokio::task::spawn_blocking(move || {
			plan(&sources).map(|mut planned| {
				if let Some(only) = rest.and_then(|rest| rest.only) {
					keep_only(&mut planned, &only);
				}
				let fingerprint = fingerprint(&planned);
				(planned, fingerprint)
			})
		})
		.await
		.map_err(|e| e.to_string())
		.and_then(|planned| planned.map_err(|e| e.to_string()));
		let (planned, fingerprint) = match planned {
			Ok((planned, fingerprint)) if !planned.is_empty() => (planned, fingerprint),
			unusable => {
				let error = match &unusable {
					Err(error) => format!("Cannot read the files to send: {error}"),
					Ok(_) => "Nothing to send".to_string(),
				};
				if saved.is_some() {
					return Err(sending.source_changed(Some(error)));
				}
				return Err(sending.end(
					WingdropOutgoingState::Failed,
					WingdropCause::TransferFailed,
					Some(error.clone()),
					None,
					error,
				));
			}
		};
		if saved
			.as_ref()
			.is_some_and(|saved| saved.fingerprint != fingerprint)
		{
			return Err(sending.source_changed(None));
		}

		// Held until the end: the receiver may repeat its decision, and hears
		// that the drop is gone when nobody listens.
		let (mut decision, stopped) = context
			.wingdrop
			.register_outgoing(self.drop_id, self.device_id);
		let items: Vec<WingdropItem> = planned.iter().map(|p| p.item.clone()).collect();
		let total_bytes: u64 = items.iter().map(|item| item.size).sum();
		let offer = WingdropOffer {
			id: self.drop_id,
			// The receiver fills in who sent it from the authenticated connection.
			from_device_id: Uuid::nil(),
			from_device_name: String::new(),
			file_count: items.iter().map(|item| item.file_count).sum(),
			total_bytes,
			items,
			expires_at: Timestamp::now(),
			auto_accepted: false,
			resumable: true,
			continues: self.rest.as_ref().map(|rest| rest.continues),
		};
		sending.files = history_files(&planned);
		sending.update(|drop| {
			drop.file_count = offer.file_count;
			drop.total_bytes = total_bytes;
		});
		if let Some(drop) = context.wingdrop.outgoing_drop(self.drop_id) {
			context.wingdrop.history.sending(SentDrop {
				drop,
				library_id: ctx.library().id(),
				items: offer.items.clone(),
				sources: planned.iter().map(|item| item.source.clone()).collect(),
				continues: offer.continues,
			});
		}

		let resumed = saved.is_some();
		let (mut state, destinations) = match saved {
			Some(Saved {
				destinations: Some(ref destinations),
				..
			}) => {
				let destinations = destinations.clone();
				(saved.expect("matched above"), destinations)
			}
			saved => {
				self.offer(
					&ctx,
					&mut sending,
					offer,
					saved.unwrap_or_else(|| Saved {
						receiver: receiver.clone(),
						fingerprint,
						offered_at: Timestamp::now(),
						can_resume: false,
						destinations: None,
						done: 0,
						last_contact: Timestamp::now(),
					}),
					resumed,
					&mut decision,
					&stopped,
				)
				.await?
			}
		};
		if destinations.len() != planned.len() {
			let error = "The receiver answered with a different item list".to_string();
			return Err(sending.end(
				WingdropOutgoingState::Failed,
				WingdropCause::Refused,
				Some(error.clone()),
				Some("Destinations do not match the offer"),
				error,
			));
		}

		let files: Vec<(&String, &PlannedFile)> = planned
			.iter()
			.zip(&destinations)
			.flat_map(|(item, destination)| item.files.iter().map(move |file| (destination, file)))
			.collect();
		let delivered: u64 = files[..state.done.min(files.len())]
			.iter()
			.map(|(_, file)| file.size)
			.sum();
		sending.update(|drop| {
			drop.state = WingdropOutgoingState::Sending;
			drop.sent_bytes = delivered.min(total_bytes);
		});
		ctx.progress(Progress::Generic(
			GenericProgress::new(0.0, "Sending", "Preparing transfer")
				.with_bytes(delivered, total_bytes),
		));
		let started = Instant::now();
		let done = Arc::new(AtomicU64::new(delivered));
		let mut saved_at = Instant::now();
		// Whether the receiver may have more than this job knows. The end of an
		// earlier drop may have been lost on the way.
		let mut unsure = resumed || state.can_resume && self.rest.is_some();
		// Nothing moves until the receiver answers, which may take a while.
		let mut away = resumed;
		for (destination, file) in files.iter().skip(state.done) {
			let local = file.local.as_path();
			let target = target_path(destination, &file.relative);
			let before = done.load(Ordering::Relaxed);
			let label = local
				.file_name()
				.map(|n| n.to_string_lossy().into_owned())
				.unwrap_or_default();
			let (mut futile, mut restart, mut restarted) = (0, false, false);
			loop {
				if let Some(reason) = stopped.get() {
					return Err(sending.stopped_by_receiver(reason.clone(), &receiver));
				}
				ctx.check_interrupt().await?;

				let mut offset = 0;
				if unsure {
					if away {
						sending.set_paused(true);
					}
					let resume = WingdropMessage::Resume {
						drop_id: self.drop_id,
						path: target.clone(),
						size: file.size,
						restart,
					};
					let patience = PAUSED_TTL.saturating_sub(since(state.last_contact));
					let reply = sending
						.reach(&ctx, &stopped, &receiver, resume, patience)
						.await
						.map_err(|why| sending.unanswered(why, &receiver))?;
					state.last_contact = Timestamp::now();
					restart = false;
					let digest = match reply {
						WingdropMessage::ResumeFrom { landed: true, .. } => break,
						WingdropMessage::ResumeFrom {
							offset: at, digest, ..
						} => {
							offset = at.min(file.size);
							digest
						}
						_ => None,
					};
					// What the receiver has came from the planned file.
					match file.is_unchanged() {
						Ok(true) => {}
						Ok(false) => {
							return Err(sending.source_changed(Some(format!(
								"{} changed while the drop was paused",
								local.display()
							))))
						}
						Err(error) => {
							return Err(self
								.end_after_failed_file(&mut sending, &context, local, &label, error)
								.await)
						}
					}
					if offset > 0 && !matches_receiver(local, offset, digest).await {
						restart = true;
						continue;
					}
					if offset > 0 {
						ctx.log(format!("Continuing {label} at byte {offset}"));
					}
				}

				let reached = Arc::new(AtomicU64::new(offset));
				let progress_ctx = &ctx;
				let (counter, furthest) = (done.clone(), reached.clone());
				let to = receiver.as_str();
				let (name, drops, drop_id) = (label.clone(), &context.wingdrop, self.drop_id);
				let report = move |file_bytes: u64, _file_size: u64| {
					let now = before + file_bytes;
					counter.store(now, Ordering::Relaxed);
					furthest.store(file_bytes, Ordering::Relaxed);
					drops.update_outgoing(drop_id, |drop| drop.sent_bytes = now.min(total_bytes));
					let fraction = if total_bytes > 0 {
						(now as f64 / total_bytes as f64).min(1.0)
					} else {
						1.0
					};
					progress_ctx.progress(Progress::Generic(
						GenericProgress::new(fraction as f32, "Sending", format!("{name} to {to}"))
							.with_current_path(WingPath::local(local))
							.with_bytes(now.min(total_bytes), total_bytes)
							.with_performance(0.0, None, Some(started.elapsed())),
					));
				};
				let report: crate::ops::files::copy::strategy::ProgressCallback<'_> =
					Box::new(report);
				let push = push_file_to_device(
					&ctx,
					local,
					self.device_id,
					target.clone(),
					offset,
					None,
					Some(&report),
				);
				// The receiver's cancel arrives as a message; stop mid-file then
				// instead of streaming the rest into refused writes.
				let result = tokio::select! {
					result = push => result,
					_ = until_stopped(&stopped) => continue,
				};
				let Err(error) = result else {
					break;
				};
				// The copy took the signal when this job was cancelled, so asking
				// the context again would find none.
				if matches!(error.downcast_ref(), Some(JobError::Interrupted)) {
					return Err(JobError::Interrupted);
				}
				// A cancel refuses writes before its message arrives here.
				let grace = tokio::time::timeout(STOP_GRACE, until_stopped(&stopped));
				if grace.await.is_ok() {
					continue;
				}
				let refused = error.downcast_ref::<ReceiverRefused>();
				// What was there before may be damaged, so all of it goes once more.
				let damaged = offset > 0
					&& !restarted
					&& refused.is_some_and(|refused| {
						matches!(refused.error_type, TransferErrorType::ChecksumMismatch)
					});
				futile = if reached.load(Ordering::Relaxed) > offset {
					0
				} else {
					futile + 1
				};
				if !state.can_resume
					|| refused.is_some() && !damaged
					|| error.is::<SharingDenied>()
					|| error.is::<SourceUnreadable>()
					|| futile >= MAX_FUTILE_ATTEMPTS
				{
					return Err(self
						.end_after_failed_file(&mut sending, &context, local, &label, error)
						.await);
				}
				ctx.log(format!("{label} broke off: {error}"));
				unsure = true;
				away = true;
				restart = damaged;
				restarted |= damaged;
			}
			done.store(before + file.size, Ordering::Relaxed);
			context.wingdrop.update_outgoing(self.drop_id, |drop| {
				drop.sent_bytes = (before + file.size).min(total_bytes)
			});
			state.done += 1;
			sending.delivered = state.done;
			state.last_contact = Timestamp::now();
			if state.can_resume && saved_at.elapsed() >= SAVE_INTERVAL {
				ctx.save_state(&state).await?;
				saved_at = Instant::now();
			}
		}

		let empty_dirs = planned
			.iter()
			.enumerate()
			.flat_map(|(index, item)| {
				item.empty_dirs
					.iter()
					.map(move |dir| (index, portable(dir)))
			})
			.collect();
		let finished = WingdropMessage::Finished {
			drop_id: self.drop_id,
			empty_dirs,
		};
		// Every file was verified there, so nothing after this withdraws them.
		sending.receiver_waits = false;
		let patience = if state.can_resume {
			ctx.save_state(&state).await?;
			PAUSED_TTL
		} else {
			Duration::ZERO
		};
		let finished = sending
			.reach(&ctx, &stopped, &receiver, finished, patience)
			.await;
		match finished {
			Ok(_) => {}
			Err(Unanswered::Interrupted(error)) => return Err(error),
			Err(Unanswered::Stopped(reason)) => {
				return Err(sending.stopped_by_receiver(reason, &receiver))
			}
			// It restarted after it kept the files, and then forgot the drop.
			Err(Unanswered::Rejected(reason, WingdropCause::Unreachable))
			| Err(Unanswered::GaveUp(reason)) => {
				let error = format!(
					"The files were sent, but {receiver} did not confirm the drop: {reason}"
				);
				return Err(sending.end(
					WingdropOutgoingState::Failed,
					WingdropCause::Unconfirmed,
					Some(reason),
					None,
					error,
				));
			}
			Err(Unanswered::Rejected(reason, cause)) => {
				if let Some(reason) = stopped.get() {
					return Err(sending.stopped_by_receiver(reason.clone(), &receiver));
				}
				let error = format!("{receiver} did not keep the files: {reason}");
				return Err(sending.end(
					WingdropOutgoingState::Failed,
					cause,
					Some(reason),
					None,
					error,
				));
			}
		}
		sending.update(|drop| {
			drop.state = WingdropOutgoingState::Completed;
			drop.sent_bytes = total_bytes;
		});
		ctx.log(format!("Sent {} files to {receiver}", files.len()));
		Ok(JobOutput::Custom(serde_json::json!({
			"drop_id": self.drop_id,
			"device_id": self.device_id,
			"files": files.len(),
			"bytes": total_bytes,
		})))
	}
}

impl WingdropSendJob {
	/// Offers the drop and waits for the answer. Returns the state to save and
	/// where the items go.
	async fn offer(
		&self,
		ctx: &JobContext<'_>,
		sending: &mut Sending,
		offer: WingdropOffer,
		mut state: Saved,
		again: bool,
		decision: &mut oneshot::Receiver<WingdropDecision>,
		stopped: &wingdrop::StopSignal,
	) -> JobResult<(Saved, Vec<String>)> {
		let context = sending.context.clone();
		let receiver = state.receiver.clone();
		let too_late = |sending: &mut Sending| {
			sending.end(
				WingdropOutgoingState::Expired,
				WingdropCause::NoAnswer,
				None,
				Some(wingdrop::NO_ANSWER),
				format!("{receiver} did not answer in time"),
			)
		};
		ctx.log(format!(
			"Offering {} items ({}) to {receiver}",
			offer.items.len(),
			human_bytes(offer.total_bytes)
		));
		// From here on the offer may arrive, even when its reply does not.
		sending.receiver_waits = true;
		let message = WingdropMessage::Offer(offer);
		let reply = if again {
			let patience = OFFER_TTL.saturating_sub(since(state.offered_at));
			if patience.is_zero() {
				return Err(too_late(sending));
			}
			sending
				.reach(ctx, stopped, &receiver, message.clone(), patience)
				.await
				.map_err(|why| sending.unanswered(why, &receiver))?
		} else {
			match wingdrop::send_message(&context, self.device_id, message.clone()).await {
				Ok(reply) => reply,
				Err(SendError::Rejected(reason, cause)) => {
					let error = format!("{receiver} refused the offer: {reason}");
					return Err(sending.end(
						WingdropOutgoingState::Failed,
						cause,
						Some(reason),
						None,
						error,
					));
				}
				Err(SendError::Unreachable(reason)) => {
					let cause = match WingdropCause::of(&reason) {
						WingdropCause::NetworkingOff => WingdropCause::NetworkingOff,
						_ => WingdropCause::Unreachable,
					};
					let error = format!(
						"Could not reach {receiver}. Check that it is on and WingDrive is open there ({reason})"
					);
					return Err(sending.end(
						WingdropOutgoingState::Failed,
						cause,
						Some(reason),
						Some("The connection was lost"),
						error,
					));
				}
			}
		};

		let (mut deadline, known, can_resume) = sending.waiting(&reply);
		sending.resumable = can_resume;
		state.can_resume = can_resume;
		state.last_contact = Timestamp::now();
		ctx.save_state(&state).await?;
		ctx.progress(Progress::Generic(GenericProgress::new(
			0.0,
			"Waiting",
			format!("Waiting for {receiver} to accept"),
		)));
		// The receiver says when time is up. This only ends the wait for one
		// that cannot say it.
		let mut answer = known.map(WingdropDecision::Accepted);
		let mut back = Box::pin(connected(&context, self.device_id));
		while answer.is_none() {
			let ask_again = tokio::select! {
				result = &mut *decision => {
					answer = Some(result.unwrap_or(WingdropDecision::Cancelled(None)));
					break;
				}
				// The answer may have been lost with the connection, or the offer
				// with a restart.
				_ = &mut back => {
					back = Box::pin(connected(&context, self.device_id));
					true
				}
				_ = tokio::time::sleep(Duration::from_millis(250)) => false,
			};
			ctx.check_interrupt().await?;
			let late = Instant::now() >= deadline;
			if can_resume && (ask_again || late) {
				match wingdrop::send_message(&context, self.device_id, message.clone()).await {
					Ok(reply) => {
						let (until, known, _) = sending.waiting(&reply);
						deadline = until;
						answer = known.map(WingdropDecision::Accepted);
					}
					Err(SendError::Rejected(reason, cause)) => {
						return Err(
							sending.unanswered(Unanswered::Rejected(reason, cause), &receiver)
						)
					}
					Err(SendError::Unreachable(_)) => {}
				}
			}
			if answer.is_none() && Instant::now() >= deadline {
				return Err(too_late(sending));
			}
		}
		match answer {
			Some(WingdropDecision::Accepted(destinations)) => {
				state.destinations = Some(destinations.clone());
				state.last_contact = Timestamp::now();
				ctx.save_state(&state).await?;
				Ok((state, destinations))
			}
			Some(WingdropDecision::Declined) => Err(sending.declined(&receiver)),
			Some(WingdropDecision::Cancelled(reason)) => {
				Err(sending.stopped_by_receiver(reason, &receiver))
			}
			None => Err(sending.stopped_by_receiver(None, &receiver)),
		}
	}

	/// Ends the drop of a job that was cancelled while it was paused. `state`
	/// is the job as the database has it.
	pub(crate) fn cancel_paused(context: &Arc<CoreContext>, state: &[u8]) {
		let job: Self = match rmp_serde::from_slice(state) {
			Ok(job) => job,
			Err(error) => {
				tracing::warn!(%error, "Could not read the Wingdrop of a cancelled job");
				return;
			}
		};
		// A drop that the other device cannot continue ended when its job paused.
		let state = context.wingdrop.outgoing_state(job.drop_id);
		if state.is_some_and(|state| !state.is_active()) {
			return;
		}
		// Ending it is what dropping the guard of a cancelled job does.
		drop(Sending {
			context: context.clone(),
			device_id: job.device_id,
			drop_id: job.drop_id,
			receiver_waits: true,
			resumable: false,
			life: None,
			files: Vec::new(),
			delivered: 0,
		});
		// Nothing tracks it when this process did not run the job.
		context.wingdrop.history.abandon(
			job.drop_id,
			WingdropResult::Cancelled,
			WingdropCause::SenderCancelled,
		);
	}

	/// Ends a drop whose file `local` did not arrive. Telling the receiver
	/// shows whether it is still there, which the error of the file does not.
	async fn end_after_failed_file(
		&self,
		sending: &mut Sending,
		context: &CoreContext,
		local: &Path,
		name: &str,
		error: impl std::fmt::Display,
	) -> JobError {
		let told = wingdrop::send_message(
			context,
			self.device_id,
			WingdropMessage::Cancelled {
				drop_id: self.drop_id,
				reason: Some(format!("Sending {name} failed")),
			},
		)
		.await;
		let (cause, tell) = match told {
			Err(SendError::Unreachable(_)) => {
				(WingdropCause::Unreachable, Some("The connection was lost"))
			}
			_ => (WingdropCause::TransferFailed, None),
		};
		sending.end(
			WingdropOutgoingState::Failed,
			cause,
			Some(format!("{name}: {error}")),
			tell,
			format!("Sending {} failed: {error}", local.display()),
		)
	}
}

/// Waits until the receiver stops the drop.
async fn until_stopped(stopped: &wingdrop::StopSignal) {
	while stopped.get().is_none() {
		tokio::time::sleep(Duration::from_millis(200)).await;
	}
}

/// Resolves when a device that was away connects again.
async fn connected(context: &CoreContext, device_id: Uuid) {
	if let Some(networking) = context.get_networking().await {
		let mut events = networking.subscribe_events();
		loop {
			match events.recv().await {
				Ok(NetworkEvent::ConnectionEstablished { device_id: id, .. })
					if id == device_id =>
				{
					return
				}
				Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
				_ => {}
			}
		}
	}
	std::future::pending().await
}

/// Whether the bytes of `local` right before `offset` are the ones the receiver
/// has there.
async fn matches_receiver(local: &Path, offset: u64, digest: Option<String>) -> bool {
	let local = local.to_path_buf();
	let ours = tokio::task::spawn_blocking(move || {
		digest_before(&mut std::fs::File::open(local)?, offset)
	})
	.await;
	matches!((ours, digest), (Ok(Ok(ours)), Some(theirs)) if ours == theirs)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn paths_for_the_receiver_use_one_separator() {
		let inner: PathBuf = ["2024", "jan", "a.jpg"].iter().collect();
		assert_eq!(portable(&inner), "2024/jan/a.jpg");
		assert_eq!(
			target_path("/home/me/photos", &inner),
			"/home/me/photos/2024/jan/a.jpg"
		);
		assert_eq!(
			target_path("C:\\Users\\me\\a.txt", Path::new("")),
			"C:\\Users\\me\\a.txt"
		);
	}

	#[test]
	fn plans_files_folders_and_empty_folders() {
		let dir = tempfile::tempdir().unwrap();
		let photos = dir.path().join("photos");
		std::fs::create_dir_all(photos.join("2024/empty")).unwrap();
		std::fs::write(photos.join("2024/a.jpg"), "aaa").unwrap();
		std::fs::write(photos.join("b.jpg"), "bb").unwrap();
		let note = dir.path().join("note.txt");
		std::fs::write(&note, "n").unwrap();
		#[cfg(unix)]
		std::os::unix::fs::symlink(&note, photos.join("link")).unwrap();

		let planned = plan(&[photos.clone(), note.clone()]).unwrap();
		assert_eq!(planned.len(), 2);
		let folder = &planned[0];
		assert_eq!(
			(folder.item.is_dir, folder.item.size, folder.item.file_count),
			(true, 5, 2)
		);
		let mut relatives: Vec<_> = folder.files.iter().map(|f| f.relative.clone()).collect();
		relatives.sort();
		assert_eq!(
			relatives,
			[PathBuf::from("2024/a.jpg"), PathBuf::from("b.jpg")]
		);
		assert_eq!(folder.empty_dirs, [PathBuf::from("2024/empty")]);
		assert_eq!(
			planned[1].item,
			WingdropItem {
				name: "note.txt".into(),
				is_dir: false,
				size: 1,
				file_count: 1,
			}
		);
		let single = &planned[1].files[0];
		assert_eq!((&single.local, &single.relative), (&note, &PathBuf::new()));
		assert!(single.is_unchanged().unwrap());
	}
}
