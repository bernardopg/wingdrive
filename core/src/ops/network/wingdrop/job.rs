//! The job that sends a Wingdrop: offer, wait for the answer, push the files.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::context::CoreContext;
use crate::domain::addressing::WingPath;
use crate::infra::event::Event;
use crate::infra::job::{generic_progress::GenericProgress, prelude::*};
use crate::ops::files::copy::strategy::push_file_to_device;
use crate::service::wingdrop::{
	self, SendError, WingdropCause, WingdropDecision, WingdropItem, WingdropMessage, WingdropOffer,
	WingdropOutgoing, WingdropOutgoingState, OFFER_TTL,
};

/// How long past its own deadline a receiver may take to say that time is up.
const ANSWER_GRACE: Duration = Duration::from_secs(15);

/// The longest a receiver may keep this device waiting for an answer.
const MAX_TIME_TO_ANSWER: Duration = Duration::from_secs(60 * 60);

/// How long to wait for the receiver's cancel after it refused a file.
const STOP_GRACE: Duration = Duration::from_secs(1);

/// Sends `sources` to the paired device `device_id` once it accepts them.
#[derive(Debug, Serialize, Deserialize, Job)]
pub struct WingdropSendJob {
	pub drop_id: Uuid,
	pub device_id: Uuid,
	pub sources: Vec<PathBuf>,
}

impl Job for WingdropSendJob {
	const NAME: &'static str = "wingdrop_send";
	// The receiver forgets an interrupted drop, so a rerun has to offer again.
	const RESUMABLE: bool = false;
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
	item: WingdropItem,
	/// (file on this device, path inside the item; empty for a single file)
	files: Vec<(PathBuf, PathBuf)>,
	empty_dirs: Vec<PathBuf>,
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
				item: WingdropItem {
					name,
					is_dir: false,
					size: meta.len(),
					file_count: 1,
				},
				files: vec![(source.clone(), PathBuf::new())],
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
						files.push((child.path(), child_relative));
					}
				}
			}
			items.push(PlannedItem {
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

/// A drop on its way. Clients read its state from here, and the receiver hears
/// how it ended unless it already knows.
struct Sending {
	context: Arc<CoreContext>,
	device_id: Uuid,
	drop_id: Uuid,
	/// Whether the receiver still counts on this drop
	receiver_waits: bool,
}

impl Sending {
	fn update(&self, change: impl FnOnce(&mut WingdropOutgoing)) {
		if let Some(drop) = self.context.wingdrop.update_outgoing(self.drop_id, change) {
			let ended = !drop.state.is_active();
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
		let receiver = wingdrop::device_name(&context, self.device_id).await;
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
			started_at: crate::timestamp::Timestamp::now(),
		});
		let mut sending = Sending {
			context: context.clone(),
			device_id: self.device_id,
			drop_id: self.drop_id,
			receiver_waits: false,
		};

		let sources = self.sources.clone();
		let planned = tokio::task::spawn_blocking(move || plan(&sources))
			.await
			.map_err(|e| e.to_string())
			.and_then(|planned| planned.map_err(|e| e.to_string()));
		let planned = match planned {
			Ok(planned) if !planned.is_empty() => planned,
			unusable => {
				let error = match &unusable {
					Err(error) => format!("Cannot read the files to send: {error}"),
					Ok(_) => "Nothing to send".to_string(),
				};
				return Err(sending.end(
					WingdropOutgoingState::Failed,
					WingdropCause::TransferFailed,
					Some(error.clone()),
					None,
					error,
				));
			}
		};

		let (decision, stopped) = context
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
			expires_at: crate::timestamp::Timestamp::now(),
			auto_accepted: false,
		};
		sending.update(|drop| {
			drop.file_count = offer.file_count;
			drop.total_bytes = total_bytes;
		});
		ctx.log(format!(
			"Offering {} items ({}) to {receiver}",
			offer.items.len(),
			human_bytes(total_bytes)
		));
		// From here on the offer may arrive, even when its reply does not.
		sending.receiver_waits = true;
		let time_to_answer =
			match wingdrop::send_message(&context, self.device_id, WingdropMessage::Offer(offer))
				.await
			{
				Ok(WingdropMessage::OfferReceived {
					expires_in_secs: Some(secs),
					..
				}) => Duration::from_secs(secs).min(MAX_TIME_TO_ANSWER),
				Ok(_) => OFFER_TTL,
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
			};

		sending.update(|drop| {
			drop.state = WingdropOutgoingState::Waiting;
			drop.expires_at = Some(
				crate::timestamp::Timestamp::now()
					+ ::time::Duration::try_from(time_to_answer).unwrap_or_default(),
			);
		});
		ctx.progress(Progress::Generic(GenericProgress::new(
			0.0,
			"Waiting",
			format!("Waiting for {receiver} to accept"),
		)));
		// The receiver says when time is up. This only ends the wait for one
		// that cannot say it.
		let deadline = Instant::now() + time_to_answer + ANSWER_GRACE;
		tokio::pin!(decision);
		let decision = loop {
			tokio::select! {
				result = &mut decision => break result.ok(),
				_ = tokio::time::sleep(Duration::from_millis(250)) => {
					ctx.check_interrupt().await?;
					if Instant::now() >= deadline {
						return Err(sending.end(
							WingdropOutgoingState::Expired,
							WingdropCause::NoAnswer,
							None,
							Some(wingdrop::NO_ANSWER),
							format!("{receiver} did not answer in time"),
						));
					}
				}
			}
		};

		let destinations = match decision {
			Some(WingdropDecision::Accepted(destinations)) => destinations,
			Some(WingdropDecision::Declined) => {
				sending.update(|drop| drop.state = WingdropOutgoingState::Declined);
				sending.receiver_waits = false;
				return Err(JobError::execution(format!(
					"{receiver} declined the files"
				)));
			}
			Some(WingdropDecision::Cancelled(reason)) => {
				return Err(sending.stopped_by_receiver(reason, &receiver));
			}
			None => return Err(sending.stopped_by_receiver(None, &receiver)),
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

		sending.update(|drop| drop.state = WingdropOutgoingState::Sending);
		ctx.progress(Progress::Generic(
			GenericProgress::new(0.0, "Sending", "Preparing transfer").with_bytes(0, total_bytes),
		));
		let started = Instant::now();
		let done = Arc::new(AtomicU64::new(0));
		let mut sent_files = 0u64;
		for (planned_item, destination) in planned.iter().zip(&destinations) {
			for (local, relative) in &planned_item.files {
				if let Some(reason) = stopped.get() {
					return Err(sending.stopped_by_receiver(reason.clone(), &receiver));
				}
				ctx.check_interrupt().await?;

				let target = target_path(destination, relative);
				let before = done.load(Ordering::Relaxed);
				let label = local
					.file_name()
					.map(|n| n.to_string_lossy().into_owned())
					.unwrap_or_default();
				let progress_ctx = &ctx;
				let counter = done.clone();
				let to = receiver.as_str();
				let (file, drops, drop_id) = (label.clone(), &context.wingdrop, self.drop_id);
				let report = move |file_bytes: u64, _file_size: u64| {
					let now = before + file_bytes;
					counter.store(now, Ordering::Relaxed);
					drops.update_outgoing(drop_id, |drop| drop.sent_bytes = now.min(total_bytes));
					let fraction = if total_bytes > 0 {
						(now as f64 / total_bytes as f64).min(1.0)
					} else {
						1.0
					};
					progress_ctx.progress(Progress::Generic(
						GenericProgress::new(fraction as f32, "Sending", format!("{file} to {to}"))
							.with_current_path(WingPath::local(local))
							.with_bytes(now.min(total_bytes), total_bytes)
							.with_performance(0.0, None, Some(started.elapsed())),
					));
				};
				let report: crate::ops::files::copy::strategy::ProgressCallback<'_> =
					Box::new(report);
				let push = push_file_to_device(&ctx, local, self.device_id, target, Some(&report));
				// The receiver's cancel arrives as a message; stop mid-file then
				// instead of streaming the rest into refused writes.
				let result = tokio::select! {
					result = push => Some(result),
					_ = until_stopped(&stopped) => None,
				};
				if let Some(Err(error)) = result {
					// The copy took the signal when this job was cancelled, so asking
					// the context again would find none.
					if matches!(error.downcast_ref(), Some(JobError::Interrupted)) {
						return Err(JobError::Interrupted);
					}
					// A cancel refuses writes before its message arrives here.
					let grace = tokio::time::timeout(STOP_GRACE, until_stopped(&stopped));
					if grace.await.is_err() {
						return Err(self
							.end_after_failed_file(&mut sending, &context, local, &label, error)
							.await);
					}
				}
				if let Some(reason) = stopped.get() {
					return Err(sending.stopped_by_receiver(reason.clone(), &receiver));
				}
				done.store(
					before + std::fs::metadata(local).map(|m| m.len()).unwrap_or(0),
					Ordering::Relaxed,
				);
				sent_files += 1;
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
		let finished = wingdrop::send_message(
			&context,
			self.device_id,
			WingdropMessage::Finished {
				drop_id: self.drop_id,
				empty_dirs,
			},
		)
		.await;
		// Every file was verified there, so nothing after this withdraws them.
		sending.receiver_waits = false;
		match finished {
			Ok(_) => {}
			Err(SendError::Rejected(reason, cause)) => {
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
			Err(SendError::Unreachable(reason)) => {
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
		}
		sending.update(|drop| {
			drop.state = WingdropOutgoingState::Completed;
			drop.sent_bytes = total_bytes;
		});
		ctx.log(format!("Sent {sent_files} files to {receiver}"));
		Ok(JobOutput::Custom(serde_json::json!({
			"drop_id": self.drop_id,
			"device_id": self.device_id,
			"files": sent_files,
			"bytes": total_bytes,
		})))
	}
}

impl WingdropSendJob {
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
		let mut relatives: Vec<_> = folder.files.iter().map(|(_, r)| r.clone()).collect();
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
		assert_eq!(planned[1].files, [(note, PathBuf::new())]);
	}
}
