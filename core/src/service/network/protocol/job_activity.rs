//! Job activity protocol for sharing job status across devices

use super::{
	frame::{self, FrameError, MAX_JOB_EVENT},
	ProtocolEvent, ProtocolHandler,
};
use crate::{
	context::CoreContext,
	infra::{
		event::{Event, EventBus, EventSubscriber},
		job::{
			generic_progress::GenericProgress, output::JobOutput, owners::JobOwners,
			types::JobStatus,
		},
	},
	library::{
		access::{authorize, Action, Resource},
		sharing::ShareTarget,
		SharingGate,
	},
	service::network::{
		device::DeviceRegistry,
		utils::{self, get_or_create_connection},
		NetworkingError, Result,
	},
};
use async_trait::async_trait;

use iroh::{endpoint::Connection, Endpoint, EndpointId};
use serde::{Deserialize, Serialize};
use std::{
	collections::HashMap,
	sync::Arc,
	time::{Duration, Instant},
};
use tokio::sync::{broadcast::error::RecvError, Mutex, RwLock};
use tracing::{debug, error, info, warn};
use uuid::Uuid;

pub use super::super::core::JOB_ACTIVITY_ALPN;

/// Largest subscribe frame the handler reads. The length comes from the peer
/// before its device is looked up, so it is checked before allocating.
const MAX_SUBSCRIBE_SIZE: usize = 64 * 1024;

/// Messages exchanged in the job activity protocol
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JobActivityMessage {
	/// Subscribe to job events from this device
	Subscribe {
		/// Optional: filter by library_id
		library_id: Option<Uuid>,
	},

	/// Unsubscribe from job events
	Unsubscribe,

	/// Job event notification (one-way broadcast)
	JobEvent {
		/// ID of the library this job belongs to
		library_id: Uuid,

		/// Device ID that's running the job
		device_id: Uuid,

		/// Event payload
		event: RemoteJobEvent,
	},
}

/// Remote job events that can be broadcast to other devices
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum RemoteJobEvent {
	JobQueued {
		job_id: String,
		job_type: String,
		timestamp: crate::timestamp::Timestamp,
	},
	JobStarted {
		job_id: String,
		job_type: String,
		timestamp: crate::timestamp::Timestamp,
	},
	JobProgress {
		job_id: String,
		job_type: String,
		progress: f64,
		message: Option<String>,
		generic_progress: Option<GenericProgress>,
		timestamp: crate::timestamp::Timestamp,
	},
	JobCompleted {
		job_id: String,
		job_type: String,
		output: JobOutput,
		timestamp: crate::timestamp::Timestamp,
	},
	JobFailed {
		job_id: String,
		job_type: String,
		error: String,
		timestamp: crate::timestamp::Timestamp,
	},
	JobCancelled {
		job_id: String,
		job_type: String,
		timestamp: crate::timestamp::Timestamp,
	},
	JobPaused {
		job_id: String,
		timestamp: crate::timestamp::Timestamp,
	},
	JobResumed {
		job_id: String,
		timestamp: crate::timestamp::Timestamp,
	},
}

/// Subscription information for a remote device
struct Subscription {
	/// The stream that owns this entry, so a replaced stream does not remove
	/// its successor when it ends.
	stream_id: Uuid,
	node_id: EndpointId,
	event_tx: tokio::sync::mpsc::UnboundedSender<JobActivityMessage>,
	library_filter: Option<Uuid>,
	last_activity: crate::timestamp::Timestamp,
}

/// Limits how often a job tells other devices about its progress.
///
/// A report that comes too early is held back and not lost: it goes when its time has come or
/// right before the job ends or pauses, unless a newer one took its place.
struct ProgressThrottle {
	last_sent: HashMap<String, Instant>,
	min_interval: Duration,
	held: HashMap<String, Event>,
}

impl ProgressThrottle {
	fn new(min_interval: Duration) -> Self {
		Self {
			last_sent: HashMap::new(),
			min_interval,
			held: HashMap::new(),
		}
	}

	/// When the first report that was held back may go.
	fn due(&self) -> Option<Instant> {
		let sent = self.held.keys().filter_map(|job| self.last_sent.get(job));
		sent.min().map(|sent| *sent + self.min_interval)
	}

	/// A report that was held back and may go now.
	fn take_due(&mut self) -> Option<Event> {
		let now = Instant::now();
		let is_due = |job: &&String| {
			let sent = self.last_sent.get(*job);
			sent.is_none_or(|sent| now.duration_since(*sent) >= self.min_interval)
		};
		let job = self.held.keys().find(is_due)?.clone();
		self.held.remove(&job)
	}

	/// The report that has to go before `event`, because its job reports nothing more for now.
	fn take_before(&mut self, event: &Event) -> Option<Event> {
		let (Event::JobCompleted { job_id, .. }
		| Event::JobFailed { job_id, .. }
		| Event::JobCancelled { job_id, .. }
		| Event::JobPaused { job_id, .. }) = event
		else {
			return None;
		};
		let report = self.held.remove(job_id)?;
		self.last_sent.remove(job_id);
		Some(report)
	}

	fn should_send(&mut self, job_id: &str) -> bool {
		let now = Instant::now();

		if let Some(last) = self.last_sent.get(job_id) {
			if now.duration_since(*last) < self.min_interval {
				return false;
			}
		}

		self.last_sent.insert(job_id.to_string(), now);
		self.held.remove(job_id);
		true
	}

	fn cleanup(&mut self, job_id: &str) {
		self.last_sent.remove(job_id);
		self.held.remove(job_id);
	}
}

/// Protocol handler for job activity sharing
pub struct JobActivityProtocolHandler {
	/// Event bus for subscribing to job events
	event_bus: Arc<EventBus>,

	/// Device registry for node_id → device_id mapping
	device_registry: Arc<RwLock<DeviceRegistry>>,

	/// Endpoint for creating connections
	endpoint: Option<Endpoint>,

	/// Active subscriptions: device_id → subscription info
	subscriptions: Arc<RwLock<HashMap<Uuid, Subscription>>>,

	/// Cached connections (shared with NetworkingService)
	connections: Arc<RwLock<HashMap<(EndpointId, Vec<u8>), Connection>>>,

	/// Local device ID
	device_id: Uuid,

	/// Library ID for filtering (optional)
	library_id: Option<Uuid>,

	/// Progress throttle for network efficiency
	throttle: Arc<Mutex<ProgressThrottle>>,

	/// Says which library a job works for, as events name files and paths.
	/// `None` forwards every event.
	job_owners: Option<Arc<JobOwners>>,

	/// Says which device may use the library of a job. `None` asks only the
	/// library.
	context: Option<Arc<CoreContext>>,
}

impl JobActivityProtocolHandler {
	/// Create a new job activity protocol handler
	pub fn new(
		event_bus: Arc<EventBus>,
		device_registry: Arc<RwLock<DeviceRegistry>>,
		endpoint: Option<Endpoint>,
		connections: Arc<RwLock<HashMap<(EndpointId, Vec<u8>), Connection>>>,
		device_id: Uuid,
		library_id: Option<Uuid>,
		job_owners: Option<Arc<JobOwners>>,
		context: Option<Arc<CoreContext>>,
	) -> Self {
		let handler = Self {
			event_bus,
			device_registry,
			endpoint,
			subscriptions: Arc::new(RwLock::new(HashMap::new())),
			connections,
			device_id,
			library_id,
			throttle: Arc::new(Mutex::new(ProgressThrottle::new(Duration::from_millis(
				500,
			)))),
			job_owners,
			context,
		};

		// Start listening to event bus for job events
		handler.start_event_listener();

		handler
	}

	/// Start listening to the event bus and broadcasting job events
	fn start_event_listener(&self) {
		let event_bus = self.event_bus.clone();
		let subscriptions = self.subscriptions.clone();
		let device_id = self.device_id;
		let library_id = self.library_id;
		let throttle = self.throttle.clone();
		let job_owners = self.job_owners.clone();
		let context = self.context.clone();
		let device_registry = self.device_registry.clone();

		tokio::spawn(async move {
			let mut subscriber = event_bus.subscribe();
			let mut next = None;

			loop {
				let received = match next.take() {
					Some(event) => Ok(event),
					None => Self::next_event(&mut subscriber, &throttle).await,
				};
				match received {
					Ok(mut event) => {
						// Only broadcast job events
						if !Self::is_job_event(&event) {
							continue;
						}

						let last_report = throttle.lock().await.take_before(&event);
						if let Some(report) = last_report {
							next = Some(std::mem::replace(&mut event, report));
						}

						let Ok(gate) = Self::may_leave(job_owners.as_deref(), &event).await else {
							continue;
						};

						// Convert to remote job event
						let remote_event =
							match Self::convert_event(&event, &mut *throttle.lock().await) {
								Some(e) => e,
								None => continue,
							};

						// The daemon shares one handler across libraries. Filter the event by
						// the same library whose access policy we check below.
						let owner = match &gate {
							Some(gate) => gate.library_id().await,
							None => library_id.unwrap_or_default(),
						};
						let message = JobActivityMessage::JobEvent {
							library_id: owner,
							device_id,
							event: remote_event.clone(),
						};

						// Which of them may know about this library.
						let mut allowed = Vec::new();
						let nodes: Vec<_> = subscriptions
							.read()
							.await
							.iter()
							.map(|(device, subscription)| (*device, subscription.node_id))
							.collect();
						for (device, node) in nodes {
							let who = device_registry.read().await.paired_peer_by_node(node);
							let may = match (&context, &gate, who) {
								(None, ..) => true,
								(Some(context), Some(gate), Some(who)) => {
									let resource = Resource::Library(owner, gate);
									authorize(context, &who, Action::Read, resource)
										.await
										.is_ok()
								}
								_ => false,
							};
							if may {
								allowed.push(device);
							}
						}

						Self::broadcast_to_subscribers(subscriptions.clone(), &allowed, message)
							.await;

						// Cleanup throttle for completed/failed/cancelled jobs
						if matches!(
							remote_event,
							RemoteJobEvent::JobCompleted { .. }
								| RemoteJobEvent::JobFailed { .. }
								| RemoteJobEvent::JobCancelled { .. }
						) {
							if let RemoteJobEvent::JobCompleted { job_id, .. }
							| RemoteJobEvent::JobFailed { job_id, .. }
							| RemoteJobEvent::JobCancelled { job_id, .. } = remote_event
							{
								throttle.lock().await.cleanup(&job_id);
							}
						}
					}
					// The events of one busy moment are gone. The next ones still count.
					Err(RecvError::Lagged(missed)) => {
						warn!("Other devices miss {missed} events: they came too fast");
					}
					Err(RecvError::Closed) => break,
				}
			}
		});
	}

	/// The next event of the bus, or a report that was held back and may go now.
	async fn next_event(
		subscriber: &mut EventSubscriber,
		throttle: &Mutex<ProgressThrottle>,
	) -> std::result::Result<Event, RecvError> {
		loop {
			let due = throttle.lock().await.due();
			let its_turn = async {
				match due {
					Some(due) => tokio::time::sleep_until(due.into()).await,
					None => std::future::pending().await,
				}
			};
			tokio::select! {
				biased;
				event = subscriber.recv() => return event,
				() = its_turn => {
					if let Some(report) = throttle.lock().await.take_due() {
						return Ok(report);
					}
				}
			}
		}
	}

	/// The library a job works for, when it shares with paired devices.
	///
	/// A job nobody claims is not forwarded: its event may name files of a
	/// library that shares nothing.
	async fn may_leave(
		owners: Option<&JobOwners>,
		event: &Event,
	) -> std::result::Result<Option<SharingGate>, ()> {
		let Some(owners) = owners else {
			return Ok(None);
		};
		let (Event::JobQueued { job_id, .. }
		| Event::JobStarted { job_id, .. }
		| Event::JobProgress { job_id, .. }
		| Event::JobCompleted { job_id, .. }
		| Event::JobFailed { job_id, .. }
		| Event::JobCancelled { job_id, .. }
		| Event::JobPaused { job_id, .. }
		| Event::JobResumed { job_id, .. }) = event
		else {
			return Err(());
		};
		let gate = owners.gate_of(job_id).ok_or(())?;
		gate.check(ShareTarget::PairedDevice)
			.await
			.map(|()| Some(gate.clone()))
			.map_err(|_| ())
	}

	/// Check if an event is a job event
	fn is_job_event(event: &Event) -> bool {
		matches!(
			event,
			Event::JobQueued { .. }
				| Event::JobStarted { .. }
				| Event::JobProgress { .. }
				| Event::JobCompleted { .. }
				| Event::JobFailed { .. }
				| Event::JobCancelled { .. }
				| Event::JobPaused { .. }
				| Event::JobResumed { .. }
		)
	}

	/// Convert a local Event to a RemoteJobEvent with throttling
	fn convert_event(event: &Event, throttle: &mut ProgressThrottle) -> Option<RemoteJobEvent> {
		match event {
			Event::JobQueued {
				job_id, job_type, ..
			} => Some(RemoteJobEvent::JobQueued {
				job_id: job_id.clone(),
				job_type: job_type.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobStarted {
				job_id, job_type, ..
			} => Some(RemoteJobEvent::JobStarted {
				job_id: job_id.clone(),
				job_type: job_type.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobProgress {
				job_id,
				job_type,
				progress,
				message,
				generic_progress,
				..
			} => {
				// Apply throttling for progress events
				if !throttle.should_send(job_id) {
					throttle.held.insert(job_id.clone(), event.clone());
					return None;
				}

				Some(RemoteJobEvent::JobProgress {
					job_id: job_id.clone(),
					job_type: job_type.clone(),
					progress: *progress,
					message: message.clone(),
					generic_progress: generic_progress.clone(),
					timestamp: crate::timestamp::Timestamp::now(),
				})
			}
			Event::JobCompleted {
				job_id,
				job_type,
				output,
				..
			} => Some(RemoteJobEvent::JobCompleted {
				job_id: job_id.clone(),
				job_type: job_type.clone(),
				output: output.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobFailed {
				job_id,
				job_type,
				error,
				..
			} => Some(RemoteJobEvent::JobFailed {
				job_id: job_id.clone(),
				job_type: job_type.clone(),
				error: error.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobCancelled {
				job_id, job_type, ..
			} => Some(RemoteJobEvent::JobCancelled {
				job_id: job_id.clone(),
				job_type: job_type.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobPaused { job_id, .. } => Some(RemoteJobEvent::JobPaused {
				job_id: job_id.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			Event::JobResumed { job_id, .. } => Some(RemoteJobEvent::JobResumed {
				job_id: job_id.clone(),
				timestamp: crate::timestamp::Timestamp::now(),
			}),
			_ => None,
		}
	}

	/// Broadcast a message to all subscribed devices
	async fn broadcast_to_subscribers(
		subscriptions: Arc<RwLock<HashMap<Uuid, Subscription>>>,
		allowed: &[Uuid],
		message: JobActivityMessage,
	) {
		let subs = subscriptions.read().await;

		for (device_id, subscription) in subs.iter() {
			if !allowed.contains(device_id) {
				continue;
			}
			// Apply library filter if subscription has one
			if let (Some(sub_lib), JobActivityMessage::JobEvent { library_id, .. }) =
				(subscription.library_filter, &message)
			{
				if sub_lib != *library_id {
					continue;
				}
			}

			// Send to the channel (will be sent over stream by handle_stream)
			if subscription.event_tx.send(message.clone()).is_err() {
				debug!("Failed to send to device {} (channel closed)", device_id);
			}
		}
	}

	/// Serializes an event for a subscriber.
	///
	/// Named (map) encoding: JobOutput and progress are adjacently tagged
	/// enums, which cannot be decoded from rmp's default array encoding of
	/// their struct variants, so every remote JobCompleted was dropped.
	fn encode_event(
		mut message: JobActivityMessage,
	) -> std::result::Result<Vec<u8>, rmp_serde::encode::Error> {
		let data = rmp_serde::to_vec_named(&message)?;
		if data.len() <= MAX_JOB_EVENT {
			return Ok(data);
		}
		// The end of a job is what a subscriber waits for. No version reads its report.
		if let JobActivityMessage::JobEvent {
			event: RemoteJobEvent::JobCompleted { output, .. },
			..
		} = &mut message
		{
			*output = JobOutput::Success;
			return rmp_serde::to_vec_named(&message);
		}
		Ok(data)
	}

	/// Handle device disconnection
	pub async fn handle_device_disconnect(&self, device_id: Uuid) {
		let mut subs = self.subscriptions.write().await;
		if subs.remove(&device_id).is_some() {
			info!("Removed subscription for device {}", device_id);
		}
	}
}

#[async_trait]
impl ProtocolHandler for JobActivityProtocolHandler {
	fn protocol_name(&self) -> &str {
		"job_activity"
	}

	fn as_any(&self) -> &dyn std::any::Any {
		self
	}

	async fn handle_stream(
		&self,
		mut send: Box<dyn tokio::io::AsyncWrite + Send + Unpin>,
		mut recv: Box<dyn tokio::io::AsyncRead + Send + Unpin>,
		remote_node_id: EndpointId,
	) {
		// Create channel for receiving events to send
		let (event_tx, mut event_rx) = tokio::sync::mpsc::unbounded_channel();

		// Read length-prefixed message to get subscription request
		let msg_buf = match frame::read_frame(&mut recv, MAX_SUBSCRIBE_SIZE).await {
			Ok(Some(message)) => message,
			Ok(None) | Err(FrameError::Io(_)) => return,
			Err(e) => {
				warn!(%remote_node_id, error = %e, "Refused a job activity stream");
				return;
			}
		};

		// Deserialize subscribe message
		let message: JobActivityMessage = match rmp_serde::from_slice(&msg_buf) {
			Ok(m) => m,
			Err(e) => {
				error!("Failed to deserialize: {}", e);
				return;
			}
		};

		let (device_id, library_filter) = match message {
			JobActivityMessage::Subscribe { library_id } => {
				// Get device_id from node_id
				let device_id = {
					let registry = self.device_registry.read().await;
					match registry.paired_peer_by_node(remote_node_id) {
						Some(peer) => peer.device_id,
						None => {
							warn!("Unknown device for node {}", remote_node_id);
							return;
						}
					}
				};

				info!(
					"Device {} subscribed (library: {:?})",
					device_id, library_id
				);

				(device_id, library_id)
			}
			_ => {
				error!("Expected Subscribe message");
				return;
			}
		};

		// A device that subscribes again replaces its old stream, which then
		// sees its channel close and ends.
		let stream_id = Uuid::new_v4();
		let subscription = Subscription {
			stream_id,
			node_id: remote_node_id,
			event_tx,
			library_filter,
			last_activity: crate::timestamp::Timestamp::now(),
		};

		self.subscriptions
			.write()
			.await
			.insert(device_id, subscription);

		// Loop: receive events from channel and write to stream
		while let Some(message) = event_rx.recv().await {
			let data = match Self::encode_event(message) {
				Ok(d) => d,
				Err(e) => {
					error!("Failed to serialize: {}", e);
					continue;
				}
			};

			match frame::write_frame(&mut send, &data, MAX_JOB_EVENT).await {
				Ok(()) => {}
				// The subscriber would end the stream, so it misses this one event instead.
				Err(e @ FrameError::TooLarge { .. }) => {
					error!(%device_id, error = %e, "Left out a job event")
				}
				Err(e) => {
					error!(%device_id, error = %e, "Failed to send a job event");
					break;
				}
			}
		}

		let mut subscriptions = self.subscriptions.write().await;
		if subscriptions
			.get(&device_id)
			.is_some_and(|subscription| subscription.stream_id == stream_id)
		{
			subscriptions.remove(&device_id);
			info!("Device {} unsubscribed (stream closed)", device_id);
		}
	}

	async fn handle_request(&self, _: Uuid, _: Vec<u8>) -> Result<Vec<u8>> {
		Ok(Vec::new())
	}

	async fn handle_response(&self, _: Uuid, _: EndpointId, _: Vec<u8>) -> Result<()> {
		Ok(())
	}

	async fn handle_event(&self, _: ProtocolEvent) -> Result<()> {
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn job_completed_with_file_copy_output_round_trips() {
		let message = JobActivityMessage::JobEvent {
			library_id: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			event: RemoteJobEvent::JobCompleted {
				job_id: "job".to_string(),
				job_type: "file_copy".to_string(),
				output: JobOutput::FileCopy {
					copied_count: 1,
					failed_count: 0,
					skipped_count: 0,
					total_bytes: 7,
					errors: vec![],
				},
				timestamp: crate::timestamp::Timestamp::now(),
			},
		};

		let bytes = rmp_serde::to_vec_named(&message).unwrap();
		let decoded: JobActivityMessage = rmp_serde::from_slice(&bytes).unwrap();
		assert!(matches!(
			decoded,
			JobActivityMessage::JobEvent {
				event: RemoteJobEvent::JobCompleted {
					output: JobOutput::FileCopy {
						copied_count: 1,
						..
					},
					..
				},
				..
			}
		));
	}

	#[test]
	fn a_job_with_a_report_over_the_limit_still_ends_for_a_subscriber() {
		let completed = |report: String| JobActivityMessage::JobEvent {
			library_id: Uuid::new_v4(),
			device_id: Uuid::new_v4(),
			event: RemoteJobEvent::JobCompleted {
				job_id: "job".to_string(),
				job_type: "duplicate_detection".to_string(),
				output: JobOutput::FileUndo {
					undone_count: 1,
					skipped_count: 1,
					skipped: vec![report],
				},
				timestamp: crate::timestamp::Timestamp::now(),
			},
		};
		let sent = |message| {
			let data = JobActivityProtocolHandler::encode_event(message).unwrap();
			assert!(data.len() <= MAX_JOB_EVENT);
			match rmp_serde::from_slice(&data).unwrap() {
				JobActivityMessage::JobEvent {
					event: RemoteJobEvent::JobCompleted { job_id, output, .. },
					..
				} => (job_id, output),
				other => panic!("unexpected {other:?}"),
			}
		};
		let (_, report) = sent(completed("short".to_string()));
		assert!(matches!(report, JobOutput::FileUndo { .. }));
		let (job, report) = sent(completed("x".repeat(MAX_JOB_EVENT)));
		assert_eq!(job, "job");
		assert!(matches!(report, JobOutput::Success));
	}

	use crate::service::network::device::registry::tests::{pair_stale_phone, test_registry};
	use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};

	struct Fixture {
		handler: Arc<JobActivityProtocolHandler>,
		bus: Arc<EventBus>,
		device_id: Uuid,
		node_id: EndpointId,
		library_id: Uuid,
		_dir: tempfile::TempDir,
	}

	async fn fixture() -> Fixture {
		let (mut registry, dir) = test_registry();
		let (device_id, node_id) = pair_stale_phone(&mut registry).await;
		let bus = Arc::new(EventBus::default());
		let library_id = Uuid::new_v4();
		let handler = Arc::new(JobActivityProtocolHandler::new(
			bus.clone(),
			Arc::new(RwLock::new(registry)),
			None,
			Arc::default(),
			Uuid::new_v4(),
			Some(library_id),
			None,
			None,
		));
		Fixture {
			handler,
			bus,
			device_id,
			node_id,
			library_id,
			_dir: dir,
		}
	}

	fn open(
		handler: &Arc<JobActivityProtocolHandler>,
		node_id: EndpointId,
	) -> (DuplexStream, tokio::task::JoinHandle<()>) {
		let (client, server) = tokio::io::duplex(64 * 1024);
		let (read, write) = tokio::io::split(server);
		let handler = handler.clone();
		let task = tokio::spawn(async move {
			handler
				.handle_stream(Box::new(write), Box::new(read), node_id)
				.await;
		});
		(client, task)
	}

	async fn write_frame(stream: &mut DuplexStream, payload: &[u8]) {
		stream
			.write_all(&(payload.len() as u32).to_be_bytes())
			.await
			.unwrap();
		stream.write_all(payload).await.unwrap();
		stream.flush().await.unwrap();
	}

	async fn subscribe(
		f: &Fixture,
		library_id: Option<Uuid>,
	) -> (DuplexStream, tokio::task::JoinHandle<()>) {
		let previous = f
			.handler
			.subscriptions
			.read()
			.await
			.get(&f.device_id)
			.map(|s| s.stream_id);
		let (mut stream, task) = open(&f.handler, f.node_id);
		let message = rmp_serde::to_vec(&JobActivityMessage::Subscribe { library_id }).unwrap();
		write_frame(&mut stream, &message).await;
		tokio::time::timeout(Duration::from_secs(5), async {
			loop {
				let current = f
					.handler
					.subscriptions
					.read()
					.await
					.get(&f.device_id)
					.map(|s| s.stream_id);
				if current.is_some() && current != previous {
					break;
				}
				tokio::time::sleep(Duration::from_millis(5)).await;
			}
		})
		.await
		.expect("the subscription is stored");
		(stream, task)
	}

	async fn next_event(stream: &mut DuplexStream) -> Option<JobActivityMessage> {
		let read = async {
			let mut len = [0u8; 4];
			stream.read_exact(&mut len).await.ok()?;
			let mut payload = vec![0u8; u32::from_be_bytes(len) as usize];
			stream.read_exact(&mut payload).await.ok()?;
			rmp_serde::from_slice(&payload).ok()
		};
		tokio::time::timeout(Duration::from_millis(500), read)
			.await
			.ok()
			.flatten()
	}

	fn queued(job_id: &str) -> Event {
		Event::JobQueued {
			job_id: job_id.to_string(),
			job_type: "indexer".to_string(),
			device_id: Uuid::new_v4(),
		}
	}

	#[tokio::test]
	async fn a_new_subscription_replaces_the_old_stream_and_keeps_receiving() {
		let f = fixture().await;
		let (_old, old_task) = subscribe(&f, None).await;
		let (mut new, _new_task) = subscribe(&f, None).await;

		// The replaced stream ends without removing its successor.
		tokio::time::timeout(Duration::from_secs(5), old_task)
			.await
			.expect("the replaced stream ends")
			.unwrap();
		assert!(f
			.handler
			.subscriptions
			.read()
			.await
			.contains_key(&f.device_id));

		f.bus.emit(queued("job-1"));
		match next_event(&mut new).await {
			Some(JobActivityMessage::JobEvent {
				library_id,
				event: RemoteJobEvent::JobQueued { job_id, .. },
				..
			}) => {
				assert_eq!(library_id, f.library_id);
				assert_eq!(job_id, "job-1");
			}
			other => panic!("expected the queued job, got {other:?}"),
		}
	}

	fn progress(job_id: &str, progress: f64) -> Event {
		Event::JobProgress {
			job_id: job_id.to_string(),
			job_type: "indexer".to_string(),
			device_id: Uuid::new_v4(),
			progress,
			message: None,
			generic_progress: None,
		}
	}

	/// The next event on the wire, as a word and the progress it reports.
	async fn heard(stream: &mut DuplexStream) -> (&'static str, Option<f64>) {
		let next = async {
			loop {
				if let Some(message) = next_event(stream).await {
					return message;
				}
			}
		};
		let message = tokio::time::timeout(Duration::from_secs(10), next).await;
		match message.expect("an event arrives") {
			JobActivityMessage::JobEvent { event, .. } => match event {
				RemoteJobEvent::JobProgress { progress, .. } => ("progress", Some(progress)),
				RemoteJobEvent::JobFailed { .. } => ("failed", None),
				RemoteJobEvent::JobPaused { .. } => ("paused", None),
				RemoteJobEvent::JobQueued { .. } => ("queued", None),
				other => panic!("unexpected {other:?}"),
			},
			other => panic!("unexpected {other:?}"),
		}
	}

	/// Another device used to keep the first of three quick reports, for as long as it showed a
	/// job that had failed or was paused.
	#[tokio::test]
	async fn the_last_report_of_a_job_arrives_before_its_end() {
		let f = fixture().await;
		let (mut stream, _task) = subscribe(&f, None).await;
		let device_id = Uuid::new_v4();
		for (job, end, word) in [
			(
				"fails",
				Event::JobFailed {
					job_id: "fails".into(),
					job_type: "indexer".into(),
					device_id,
					error: "disk full".into(),
				},
				"failed",
			),
			(
				"pauses",
				Event::JobPaused {
					job_id: "pauses".into(),
					device_id,
				},
				"paused",
			),
		] {
			for fraction in [0.1, 0.5, 0.9] {
				f.bus.emit(progress(job, fraction));
			}
			f.bus.emit(end);
			assert_eq!(heard(&mut stream).await, ("progress", Some(0.1)));
			assert_eq!(heard(&mut stream).await, ("progress", Some(0.9)));
			assert_eq!(heard(&mut stream).await, (word, None));
		}

		// A job that goes on and says nothing more for a while is up to date too.
		for fraction in [0.1, 0.2, 0.3] {
			f.bus.emit(progress("works", fraction));
		}
		assert_eq!(heard(&mut stream).await, ("progress", Some(0.1)));
		assert_eq!(heard(&mut stream).await, ("progress", Some(0.3)));
	}

	#[tokio::test]
	async fn a_moment_with_too_many_events_does_not_end_the_reports() {
		let f = fixture().await;
		let (mut stream, _task) = subscribe(&f, None).await;
		// The listener gets no turn between these, so it falls behind.
		for _ in 0..50_000 {
			f.bus.emit(Event::IndexingStarted {
				location_id: Uuid::nil(),
			});
		}
		f.bus.emit(queued("afterwards"));
		tokio::time::sleep(Duration::from_millis(50)).await;
		f.bus.emit(queued("later"));
		assert_eq!(heard(&mut stream).await, ("queued", None));
	}

	#[tokio::test]
	async fn subscriptions_only_get_events_for_their_library() {
		let f = fixture().await;
		let (mut other, _task) = subscribe(&f, Some(Uuid::new_v4())).await;
		f.bus.emit(queued("job-2"));
		assert!(next_event(&mut other).await.is_none());

		let (mut matching, _task) = subscribe(&f, Some(f.library_id)).await;
		f.bus.emit(Event::JobPaused {
			job_id: "job-2".to_string(),
			device_id: Uuid::new_v4(),
		});
		assert!(matches!(
			next_event(&mut matching).await,
			Some(JobActivityMessage::JobEvent {
				event: RemoteJobEvent::JobPaused { .. },
				..
			})
		));

		f.handler.handle_device_disconnect(f.device_id).await;
		assert!(f.handler.subscriptions.read().await.is_empty());
		// Disconnecting twice is harmless.
		f.handler.handle_device_disconnect(f.device_id).await;
	}

	#[tokio::test]
	async fn only_jobs_of_libraries_that_share_leave_the_device() {
		use crate::library::{SharingGate, SharingPolicy};

		let owners = JobOwners::default();
		for (job, protected, policy) in [
			("open library", false, None),
			("closed by its owner", false, Some(SharingPolicy::Off)),
			("protected", true, None),
			(
				"protected and shared",
				true,
				Some(SharingPolicy::PairedDevices),
			),
		] {
			owners.record(job, SharingGate::for_tests(protected, policy));
		}
		for (job, leaves) in [
			("open library", true),
			("closed by its owner", false),
			("protected", false),
			("protected and shared", true),
			("nobody claims it", false),
		] {
			let event = queued(job);
			assert_eq!(
				JobActivityProtocolHandler::may_leave(Some(&owners), &event)
					.await
					.is_ok(),
				leaves,
				"{job}"
			);
		}

		// The same decision on a real stream.
		let mut f = fixture().await;
		f.handler = Arc::new(JobActivityProtocolHandler::new(
			f.bus.clone(),
			f.handler.device_registry.clone(),
			None,
			Arc::default(),
			Uuid::new_v4(),
			Some(f.library_id),
			Some(Arc::new(owners)),
			None,
		));
		let (mut stream, _task) = subscribe(&f, None).await;
		f.bus.emit(queued("protected"));
		f.bus.emit(queued("open library"));
		assert!(matches!(
			next_event(&mut stream).await,
			Some(JobActivityMessage::JobEvent {
				event: RemoteJobEvent::JobQueued { job_id, .. },
				..
			}) if job_id == "open library"
		));
	}

	#[tokio::test]
	async fn invalid_subscriptions_end_the_stream() {
		let f = fixture().await;
		let stranger = iroh::SecretKey::generate().public();
		let subscribe =
			rmp_serde::to_vec(&JobActivityMessage::Subscribe { library_id: None }).unwrap();
		let unsubscribe = rmp_serde::to_vec(&JobActivityMessage::Unsubscribe).unwrap();

		for (node, payload) in [
			(stranger, subscribe.as_slice()),
			(f.node_id, unsubscribe.as_slice()),
			(f.node_id, b"\xc1".as_slice()),
		] {
			let (mut stream, task) = open(&f.handler, node);
			write_frame(&mut stream, payload).await;
			tokio::time::timeout(Duration::from_secs(5), task)
				.await
				.expect("the stream ends")
				.unwrap();
		}

		// An oversized length is refused before the body is read.
		let (mut stream, task) = open(&f.handler, f.node_id);
		stream.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
		tokio::time::timeout(Duration::from_secs(5), task)
			.await
			.expect("the oversized frame ends the stream")
			.unwrap();

		// So do streams that close before a full frame.
		let (mut stream, task) = open(&f.handler, f.node_id);
		stream.write_all(&[0, 0]).await.unwrap();
		drop(stream);
		task.await.unwrap();
		let (mut stream, task) = open(&f.handler, f.node_id);
		stream.write_all(&8u32.to_be_bytes()).await.unwrap();
		drop(stream);
		task.await.unwrap();

		assert!(f.handler.subscriptions.read().await.is_empty());
		assert_eq!(f.handler.protocol_name(), "job_activity");
		assert!(f
			.handler
			.handle_request(f.device_id, vec![])
			.await
			.unwrap()
			.is_empty());
		f.handler
			.handle_response(f.device_id, f.node_id, vec![])
			.await
			.unwrap();
		f.handler
			.handle_event(ProtocolEvent::DeviceDisconnected {
				device_id: f.device_id,
			})
			.await
			.unwrap();
		assert!(f
			.handler
			.as_any()
			.downcast_ref::<JobActivityProtocolHandler>()
			.is_some());
	}

	#[test]
	fn every_job_event_converts_and_progress_is_throttled() {
		let device_id = Uuid::new_v4();
		let id = || "job".to_string();
		let kind = || "copy".to_string();
		let mut throttle = ProgressThrottle::new(Duration::from_secs(60));
		let progress = Event::JobProgress {
			job_id: id(),
			job_type: kind(),
			device_id,
			progress: 0.5,
			message: Some("half".to_string()),
			generic_progress: None,
		};
		let events = [
			Event::JobQueued {
				job_id: id(),
				job_type: kind(),
				device_id,
			},
			Event::JobStarted {
				job_id: id(),
				job_type: kind(),
				device_id,
			},
			progress.clone(),
			Event::JobCompleted {
				job_id: id(),
				job_type: kind(),
				device_id,
				output: JobOutput::FileCopy {
					copied_count: 1,
					failed_count: 0,
					skipped_count: 0,
					total_bytes: 1,
					errors: vec![],
				},
			},
			Event::JobFailed {
				job_id: id(),
				job_type: kind(),
				device_id,
				error: "disk full".to_string(),
			},
			Event::JobCancelled {
				job_id: id(),
				job_type: kind(),
				device_id,
			},
			Event::JobPaused {
				job_id: id(),
				device_id,
			},
			Event::JobResumed {
				job_id: id(),
				device_id,
			},
		];
		let converted: Vec<_> = events
			.iter()
			.map(|event| {
				assert!(JobActivityProtocolHandler::is_job_event(event));
				JobActivityProtocolHandler::convert_event(event, &mut throttle)
					.expect("a remote event")
			})
			.collect();
		assert!(matches!(converted[0], RemoteJobEvent::JobQueued { .. }));
		assert!(matches!(converted[1], RemoteJobEvent::JobStarted { .. }));
		assert!(matches!(
			&converted[2],
			RemoteJobEvent::JobProgress { progress, message: Some(m), .. } if *progress == 0.5 && m == "half"
		));
		assert!(matches!(converted[3], RemoteJobEvent::JobCompleted { .. }));
		assert!(matches!(
			&converted[4],
			RemoteJobEvent::JobFailed { error, .. } if error == "disk full"
		));
		assert!(matches!(converted[5], RemoteJobEvent::JobCancelled { .. }));
		assert!(matches!(converted[6], RemoteJobEvent::JobPaused { .. }));
		assert!(matches!(converted[7], RemoteJobEvent::JobResumed { .. }));

		// A second progress report inside the interval is dropped until cleanup.
		assert!(JobActivityProtocolHandler::convert_event(&progress, &mut throttle).is_none());
		throttle.cleanup("job");
		assert!(JobActivityProtocolHandler::convert_event(&progress, &mut throttle).is_some());

		let other = Event::IndexingStarted {
			location_id: Uuid::new_v4(),
		};
		assert!(!JobActivityProtocolHandler::is_job_event(&other));
		assert!(JobActivityProtocolHandler::convert_event(&other, &mut throttle).is_none());
	}
}
