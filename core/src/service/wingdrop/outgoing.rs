//! The drops this device sends: where each one stands and how it ended.
//!
//! The job that sends a drop writes here, so clients read the same typed state
//! whether they followed the job or opened after it ended.

use std::collections::VecDeque;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};
use specta::Type;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::{WingdropDecision, WingdropState, MAX_ENDED};
use crate::timestamp::Timestamp;

/// What a receiver says when its user stops a drop.
pub const CANCELLED_BY_RECEIVER: &str = "Cancelled by the receiving device";
/// What a sender says when its user stops a drop.
pub const CANCELLED_BY_SENDER: &str = "Cancelled by the sending device";
/// Said by either side when an offer ran out of time.
pub const NO_ANSWER: &str = "No answer in time";
/// What a receiver answers when a declined drop is offered again.
pub const DECLINED: &str = "The files were declined";
/// Said by the sender when the files are not the offered ones any more.
pub const SOURCE_CHANGED: &str = "The files changed while the drop was paused";
pub(super) const NO_LONGER_PAIRED: &str = "The devices are no longer paired";
pub(super) const NETWORKING_OFF: &str = "networking is not running";
pub(super) const STOPPED_RESPONDING: &str = "The sending device stopped responding";
/// The answer to a device that is not paired. 3.17 sends only this text.
pub(crate) const UNKNOWN_DEVICE: &str = "Unknown device";
pub(crate) const TURNED_OFF: &str = "This device is not accepting Wingdrop files";

/// Why a drop ended without delivering, the same on both devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropCause {
	/// Someone stopped it on the sending device
	SenderCancelled,
	/// Someone stopped it on the receiving device
	ReceiverCancelled,
	/// Nobody answered the offer in time
	NoAnswer,
	/// The other device could not be reached, or stopped responding
	Unreachable,
	/// Networking is off on the sending device
	NetworkingOff,
	/// The other device does not know this one, or the pairing ended
	NotPaired,
	/// Wingdrop is off on the receiving device
	TurnedOff,
	/// The receiving device refused the offer or a file
	Refused,
	/// The receiving device cannot write to its folder for received files
	NotWritable,
	/// The files do not fit on the receiving device
	NoSpace,
	/// A file could not be read, sent or stored
	TransferFailed,
	/// The files that arrived are not the ones that were offered
	Incomplete,
	/// The files on the sending device changed while the drop was paused
	SourceChanged,
	/// Every file was sent, but the receiving device did not confirm the drop
	Unconfirmed,
	/// WingDrive stopped on this device, and nothing continued the drop
	Interrupted,
	/// Anything else; the reason text says more
	Other,
}

impl WingdropCause {
	/// Whether files that had arrived stay on the receiving device. Both sides
	/// decide it from the cause, so that they agree on what is missing.
	pub fn keeps_arrived(self) -> bool {
		matches!(
			self,
			Self::Unreachable
				| Self::Refused
				| Self::NotWritable
				| Self::NoSpace
				| Self::TransferFailed
				| Self::SourceChanged
		)
	}

	/// Whether something went wrong, unlike a drop that someone stopped.
	pub fn is_failure(self) -> bool {
		!matches!(
			self,
			Self::SenderCancelled | Self::ReceiverCancelled | Self::NoAnswer | Self::Other
		)
	}

	/// The cause behind a text from either device. Versions up to 3.17 send
	/// only the text.
	pub fn of(reason: &str) -> Self {
		match reason {
			CANCELLED_BY_SENDER => Self::SenderCancelled,
			CANCELLED_BY_RECEIVER => Self::ReceiverCancelled,
			NO_ANSWER => Self::NoAnswer,
			STOPPED_RESPONDING | "The connection was lost" => Self::Unreachable,
			UNKNOWN_DEVICE | NO_LONGER_PAIRED => Self::NotPaired,
			TURNED_OFF => Self::TurnedOff,
			NETWORKING_OFF => Self::NetworkingOff,
			SOURCE_CHANGED => Self::SourceChanged,
			DECLINED => Self::Refused,
			"The sender finished before every offered file arrived" => Self::Incomplete,
			_ if reason.starts_with("Could not answer the sending device") => Self::Unreachable,
			_ if reason.starts_with("Sending ") && reason.ends_with(" failed") => {
				Self::TransferFailed
			}
			_ => Self::Other,
		}
	}
}

/// Reads a cause a newer version may have added as `None`, not as an error
/// that loses the whole message.
pub(super) fn known_cause<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Option<WingdropCause>, D::Error> {
	let value = serde_json::Value::deserialize(deserializer)?;
	Ok(serde_json::from_value(value).ok())
}

/// Where a drop this device sends stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum WingdropOutgoingState {
	/// Reaching the other device
	Offering,
	/// The offer arrived and waits for an answer there
	Waiting,
	Sending,
	/// Accepted, and waiting for the other device to come back or for this
	/// job to be resumed
	Paused,
	Completed,
	Declined,
	/// Nobody answered in time
	Expired,
	Cancelled,
	Failed,
}

impl WingdropOutgoingState {
	pub fn is_active(self) -> bool {
		matches!(
			self,
			Self::Offering | Self::Waiting | Self::Sending | Self::Paused
		)
	}
}

/// A drop this device sends or sent, for clients that missed events.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
pub struct WingdropOutgoing {
	pub drop_id: Uuid,
	/// The job that sends it; cancelling the job stops the drop
	pub job_id: Uuid,
	pub device_id: Uuid,
	pub device_name: String,
	pub state: WingdropOutgoingState,
	/// Why the drop ended without delivering
	pub cause: Option<WingdropCause>,
	/// Details of the cause in English, when there are any
	pub reason: Option<String>,
	pub file_count: u64,
	pub total_bytes: u64,
	pub sent_bytes: u64,
	/// When the receiving device gives up on an answer, on this device's
	/// clock; only while waiting
	pub expires_at: Option<Timestamp>,
	pub started_at: Timestamp,
}

/// Set when the receiver stops a drop, with the reason it gave.
pub type StopSignal = Arc<OnceLock<Option<String>>>;

#[derive(Debug)]
pub(super) struct Outgoing {
	pub(super) device_id: Uuid,
	decision: Option<oneshot::Sender<WingdropDecision>>,
	stopped: StopSignal,
}

impl WingdropState {
	/// Starts tracking a drop this device sends. The receiver resolves the
	/// returned channel; the signal is set when the receiver stops it.
	pub fn register_outgoing(
		&self,
		drop_id: Uuid,
		device_id: Uuid,
	) -> (oneshot::Receiver<WingdropDecision>, StopSignal) {
		let (tx, rx) = oneshot::channel();
		let mut outgoing = self.outgoing.lock().unwrap();
		// A receiver may have stopped the drop while its job was paused.
		let stopped = outgoing
			.get(&drop_id)
			.map(|drop| drop.stopped.clone())
			.unwrap_or_default();
		outgoing.insert(
			drop_id,
			Outgoing {
				device_id,
				decision: Some(tx),
				stopped: stopped.clone(),
			},
		);
		(rx, stopped)
	}

	/// Keeps listening to the receiver of a drop whose job is paused. An
	/// answer is not kept: the job asks for it when it continues.
	pub fn pause_outgoing(&self, drop_id: Uuid) {
		if let Some(drop) = self.outgoing.lock().unwrap().get_mut(&drop_id) {
			drop.decision = None;
		}
	}

	pub fn forget_outgoing(&self, drop_id: Uuid) {
		self.outgoing.lock().unwrap().remove(&drop_id);
	}

	/// Delivers a decision from `device_id`; ignored unless it is the device
	/// the drop was sent to.
	pub fn resolve_outgoing(
		&self,
		drop_id: Uuid,
		device_id: Uuid,
		decision: WingdropDecision,
	) -> bool {
		let mut outgoing = self.outgoing.lock().unwrap();
		let Some(drop) = outgoing.get_mut(&drop_id) else {
			return false;
		};
		if drop.device_id != device_id {
			return false;
		}
		if let WingdropDecision::Cancelled(reason) = &decision {
			let _ = drop.stopped.set(reason.clone());
		}
		match drop.decision.take() {
			Some(tx) => tx.send(decision).is_ok(),
			// Already accepted: a cancel only raises the signal.
			None => true,
		}
	}

	/// Every drop this device is sending, then the last ones that ended, each
	/// group newest first.
	pub fn outgoing_drops(&self) -> Vec<WingdropOutgoing> {
		let sent = self.sent.lock().unwrap();
		let (active, ended): (Vec<_>, Vec<_>) = sent
			.iter()
			.cloned()
			.partition(|drop| drop.state.is_active());
		active.into_iter().chain(ended).collect()
	}

	/// A drop this device sends, or one of the last it sent.
	pub fn outgoing_drop(&self, drop_id: Uuid) -> Option<WingdropOutgoing> {
		let sent = self.sent.lock().unwrap();
		sent.iter().find(|drop| drop.drop_id == drop_id).cloned()
	}

	/// Where a drop this device sends stands.
	pub fn outgoing_state(&self, drop_id: Uuid) -> Option<WingdropOutgoingState> {
		let sent = self.sent.lock().unwrap();
		sent.iter()
			.find(|drop| drop.drop_id == drop_id)
			.map(|drop| drop.state)
	}

	/// Whether the last drop to a device that ended did not arrive although
	/// nobody stopped or declined it. The devices no longer being paired is a
	/// state of its own.
	pub fn last_drop_failed(&self, device_id: Uuid) -> bool {
		let sent = self.sent.lock().unwrap();
		sent.iter()
			.find(|drop| drop.device_id == device_id && !drop.state.is_active())
			.is_some_and(|drop| {
				drop.state == WingdropOutgoingState::Failed
					// Neither says anything about the way to the device.
					&& !matches!(
						drop.cause,
						Some(WingdropCause::NotPaired | WingdropCause::NetworkingOff)
					)
			})
	}

	/// Remembers a drop that is about to be offered, or continues.
	pub fn track_outgoing(&self, drop: WingdropOutgoing) {
		let mut sent = self.sent.lock().unwrap();
		sent.retain(|earlier| earlier.drop_id != drop.drop_id);
		sent.push_front(drop);
		forget_oldest(&mut sent);
	}

	/// Changes a drop that has not ended and returns it as it is now. One that
	/// ended stays as it ended.
	pub fn update_outgoing(
		&self,
		drop_id: Uuid,
		change: impl FnOnce(&mut WingdropOutgoing),
	) -> Option<WingdropOutgoing> {
		let mut sent = self.sent.lock().unwrap();
		let drop = sent
			.iter_mut()
			.find(|drop| drop.drop_id == drop_id && drop.state.is_active())?;
		change(drop);
		if drop.state != WingdropOutgoingState::Waiting {
			drop.expires_at = None;
		}
		Some(drop.clone())
	}
}

/// Keeps the last drops that ended and every active one.
fn forget_oldest(sent: &mut VecDeque<WingdropOutgoing>) {
	let mut ended = 0;
	sent.retain(|drop| {
		ended += usize::from(!drop.state.is_active());
		drop.state.is_active() || ended <= MAX_ENDED
	});
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sending(state: WingdropOutgoingState) -> WingdropOutgoing {
		WingdropOutgoing {
			drop_id: Uuid::new_v4(),
			job_id: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			device_name: "phone".into(),
			state,
			cause: None,
			reason: None,
			file_count: 1,
			total_bytes: 3,
			sent_bytes: 0,
			expires_at: Some(Timestamp::now()),
			started_at: Timestamp::now(),
		}
	}

	#[test]
	fn an_ended_drop_keeps_its_result_and_old_ones_are_forgotten() {
		let state = WingdropState::new();
		let first = sending(WingdropOutgoingState::Waiting);
		state.track_outgoing(first.clone());
		let declined = state
			.update_outgoing(first.drop_id, |drop| {
				drop.state = WingdropOutgoingState::Declined
			})
			.unwrap();
		assert_eq!(declined.expires_at, None);
		// The guard of the job reports a cancel after every ending.
		assert!(state
			.update_outgoing(first.drop_id, |drop| {
				drop.state = WingdropOutgoingState::Cancelled
			})
			.is_none());

		let active = sending(WingdropOutgoingState::Sending);
		state.track_outgoing(active.clone());
		for _ in 0..MAX_ENDED + 5 {
			state.track_outgoing(sending(WingdropOutgoingState::Completed));
		}
		let drops = state.outgoing_drops();
		assert_eq!(drops.len(), MAX_ENDED + 1);
		assert_eq!(drops[0].drop_id, active.drop_id);
		assert!(!drops.contains(&declined));
	}

	#[test]
	fn the_texts_of_3_17_have_a_cause() {
		for (reason, cause) in [
			(
				"Cancelled by the sending device",
				WingdropCause::SenderCancelled,
			),
			(
				"Cancelled by the receiving device",
				WingdropCause::ReceiverCancelled,
			),
			("No answer in time", WingdropCause::NoAnswer),
			("The connection was lost", WingdropCause::Unreachable),
			(
				"The sending device stopped responding",
				WingdropCause::Unreachable,
			),
			("Unknown device", WingdropCause::NotPaired),
			("The devices are no longer paired", WingdropCause::NotPaired),
			(
				"This device is not accepting Wingdrop files",
				WingdropCause::TurnedOff,
			),
			(
				"Sending /home/me/a.txt failed",
				WingdropCause::TransferFailed,
			),
			(
				"The sender finished before every offered file arrived",
				WingdropCause::Incomplete,
			),
			("Something new", WingdropCause::Other),
		] {
			assert_eq!(WingdropCause::of(reason), cause, "{reason}");
		}
	}
}
