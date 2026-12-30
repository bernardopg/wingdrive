//! Follows a drop this device sends until it ends.
//!
//! The daemon sends the drop, so it goes on without this process. Events tell
//! of changes at once. The state itself is asked for, as events may get lost
//! and the daemon may restart meanwhile.

use std::time::{Duration, Instant};

use anyhow::Result;
use clap::Args;
use indicatif::{ProgressBar, ProgressStyle};
use uuid::Uuid;
use wing_core::client::EventStream;
use wing_core::infra::event::Event;
use wing_core::infra::job::types::JobStatus;
use wing_core::ops::jobs::{
	control::cancel::{JobCancelInput, JobCancelOutput},
	info::{output::JobInfoOutput, query::JobInfoQueryInput},
};
use wing_core::ops::network::wingdrop::{WingdropHistoryInput, WingdropOutgoingInput};
use wing_core::service::wingdrop::{
	history::{WingdropDirection, WingdropHistoryEntry, WingdropHistoryPage, WingdropResult},
	WingdropCause, WingdropOutgoing, WingdropOutgoingState,
};

use super::{count, describe_sent, time_left};
use crate::context::{Context, OutputFormat};
use crate::util::exit::Ending;
use crate::util::prelude::*;

pub(super) const EXIT_CODES: &str = "\
Exit codes with --wait:
  0    every file arrived
  1    the command failed, see the message
  2    wrong arguments
  3    the other device declined
  4    nobody answered in time
  5    someone stopped the drop, on either device
  6    the drop failed
  7    --timeout passed first
  130  interrupted with Ctrl+C
  143  terminated";

const DECLINED: u8 = 3;
const EXPIRED: u8 = 4;
const CANCELLED: u8 = 5;
const FAILED: u8 = 6;
const TIMED_OUT: u8 = 7;
const INTERRUPTED: u8 = 130;
#[cfg(unix)]
const TERMINATED: u8 = 143;

/// How often to look when no event comes. Progress has no events.
const LOOK_EVERY: Duration = Duration::from_secs(1);

/// How long a daemon that does not answer may take to come back.
const DAEMON_PATIENCE: Duration = Duration::from_secs(60);

/// How long a drop may take to stop.
const STOP_PATIENCE: Duration = Duration::from_secs(10);

#[derive(Args, Debug, Clone, Default)]
pub struct WaitArgs {
	/// Wait until the drop ends, and exit with a code that says how
	#[arg(long)]
	pub wait: bool,
	/// Stop waiting after this time, such as 90s, 5m or 2h. The drop goes on
	#[arg(long, value_name = "TIME", requires = "wait", value_parser = parse_time)]
	pub timeout: Option<Duration>,
	/// Stop the drop, too, when the wait is interrupted or runs out of time
	#[arg(long, requires = "wait")]
	pub cancel_on_interrupt: bool,
}

pub fn parse_time(text: &str) -> Result<Duration, String> {
	let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
	let unit = match &text[digits.len()..] {
		"s" => 1,
		"m" => 60,
		"h" => 60 * 60,
		_ => return Err("use a number with s, m or h, such as 5m".to_string()),
	};
	digits
		.parse::<u32>()
		.ok()
		.filter(|amount| *amount > 0)
		.map(|amount| Duration::from_secs(u64::from(amount) * unit))
		.ok_or_else(|| "use a whole number above 0, such as 5m".to_string())
}

/// The drop to follow, and the job that sends it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Sent {
	pub drop_id: Uuid,
	pub job_id: Uuid,
}

/// Listens from before the drop exists, so nothing is missed.
pub(super) struct Wait {
	args: WaitArgs,
	events: Option<EventStream>,
	signals: Signals,
}

impl Wait {
	/// `None` when `args` do not ask to wait.
	pub(super) async fn new(ctx: &Context, args: WaitArgs) -> Result<Option<Self>> {
		if !args.wait {
			return Ok(None);
		}
		// Without events the state is still asked for.
		let events = ctx
			.core
			.subscribe_events(vec!["WingdropSendUpdated".to_string()], None)
			.await
			.ok();
		Ok(Some(Self {
			args,
			events,
			signals: Signals::new()?,
		}))
	}

	/// Shows on stderr how the drop goes, and on stdout how it ended.
	pub(super) async fn follow(mut self, ctx: &Context, sent: Sent) -> Result<()> {
		let mut view = View::default();
		eprintln!("Drop: {}", sent.drop_id);
		let out_of_time = tokio::time::sleep(self.args.timeout.unwrap_or(Duration::MAX));
		tokio::pin!(out_of_time);
		let mut silent_since = None;
		let code = 'waiting: loop {
			let found = tokio::select! {
				biased;
				code = self.signals.recv() => break code,
				_ = &mut out_of_time => break TIMED_OUT,
				found = look_up(ctx, sent) => found,
			};
			match found {
				Ok(drop) => {
					silent_since = None;
					if let Some(drop) = drop {
						view.show(&drop);
						if !drop.state.is_active() {
							return finish(ctx, &drop);
						}
					}
				}
				Err(error) if error.is::<Ending>() => return Err(error),
				Err(error) => {
					let since = *silent_since.get_or_insert_with(Instant::now);
					if since.elapsed() > DAEMON_PATIENCE {
						return Err(error.context(format!(
							"The daemon does not answer. Drop {} goes on when it runs again",
							sent.drop_id
						)));
					}
				}
			}
			let look_again = tokio::time::sleep(LOOK_EVERY);
			tokio::pin!(look_again);
			loop {
				tokio::select! {
					biased;
					code = self.signals.recv() => break 'waiting code,
					_ = &mut out_of_time => break 'waiting TIMED_OUT,
					_ = &mut look_again => break,
					event = next_event(&mut self.events) => {
						if matches!(event, Event::WingdropSendUpdated { drop } if drop.drop_id == sent.drop_id) {
							break;
						}
					}
				}
			}
		};
		drop(view);
		self.give_up(ctx, sent, code).await
	}

	/// Ends the wait before the drop ended, and says what becomes of the drop.
	async fn give_up(self, ctx: &Context, sent: Sent, code: u8) -> Result<()> {
		let why = match code {
			TIMED_OUT => "The time for waiting is over.",
			_ => "Stopped waiting.",
		};
		let stop = format!("wing network wingdrop cancel {}", sent.drop_id);
		if !self.args.cancel_on_interrupt {
			let drop = look_up(ctx, sent).await?;
			if let Some(drop) = drop.as_ref().filter(|drop| !drop.state.is_active()) {
				return finish(ctx, drop);
			}
			print_drop(ctx, drop.as_ref());
			return Err(Ending {
				code,
				message: format!("{why} The drop goes on in the daemon. Stop it with `{stop}`."),
			}
			.into());
		}
		let stopped = cancel_job(ctx, sent.job_id).await;
		let since = Instant::now();
		loop {
			let drop = look_up(ctx, sent).await?;
			match drop {
				// It may have ended by itself just before.
				Some(drop)
					if !drop.state.is_active()
						&& drop.cause != Some(WingdropCause::SenderCancelled) =>
				{
					return finish(ctx, &drop)
				}
				Some(drop) if !drop.state.is_active() => {
					print_drop(ctx, Some(&drop));
					return Err(Ending {
						code,
						message: format!("{why} The drop was stopped, too."),
					}
					.into());
				}
				drop if stopped.is_err() || since.elapsed() > STOP_PATIENCE => {
					print_drop(ctx, drop.as_ref());
					let detail = stopped
						.err()
						.map(|error| format!(" ({error})"))
						.unwrap_or_default();
					return Err(Ending {
						code,
						message: format!(
							"{why} The drop could not be stopped{detail}. Try again with `{stop}`."
						),
					}
					.into());
				}
				_ => tokio::time::sleep(Duration::from_millis(100)).await,
			}
		}
	}
}

/// The next event, or never once there are none.
async fn next_event(events: &mut Option<EventStream>) -> Event {
	if let Some(stream) = events {
		if let Some(event) = stream.recv().await {
			return event;
		}
		*events = None;
	}
	std::future::pending().await
}

/// What the daemon knows of the drop. `None` when it has not started it.
async fn look_up(ctx: &Context, sent: Sent) -> Result<Option<WingdropOutgoing>> {
	let drops: Vec<WingdropOutgoing> = execute_core_query!(ctx, WingdropOutgoingInput);
	if let Some(drop) = drops.into_iter().find(|drop| drop.drop_id == sent.drop_id) {
		return Ok(Some(drop));
	}
	// A daemon that restarted knows drops that ended from the history alone.
	let page: WingdropHistoryPage = execute_core_query!(ctx, WingdropHistoryInput::default());
	let entry = page
		.entries
		.into_iter()
		.find(|entry| entry.drop_id == sent.drop_id && entry.direction == WingdropDirection::Sent);
	if let Some(entry) = entry {
		return Ok(Some(from_history(entry, sent.job_id)));
	}
	let job: Option<JobInfoOutput> = execute_query!(
		ctx,
		JobInfoQueryInput {
			job_id: sent.job_id
		}
	);
	match job {
		Some(job) if job.status.is_terminal() => {
			let cancelled = job.status == JobStatus::Cancelled;
			Err(Ending {
				code: if cancelled { CANCELLED } else { FAILED },
				message: format!(
					"The drop ended before the files were offered: {}",
					job.error_message.as_deref().unwrap_or(if cancelled {
						"stopped on this device"
					} else {
						"no details"
					})
				),
			}
			.into())
		}
		_ => Ok(None),
	}
}

/// The state of a drop as the daemon that sent it had it.
fn from_history(entry: WingdropHistoryEntry, job_id: Uuid) -> WingdropOutgoing {
	WingdropOutgoing {
		drop_id: entry.drop_id,
		job_id,
		device_id: entry.device_id,
		device_name: entry.device_name,
		state: match entry.result {
			WingdropResult::Completed => WingdropOutgoingState::Completed,
			WingdropResult::Declined => WingdropOutgoingState::Declined,
			WingdropResult::Expired => WingdropOutgoingState::Expired,
			WingdropResult::Cancelled => WingdropOutgoingState::Cancelled,
			WingdropResult::Failed => WingdropOutgoingState::Failed,
		},
		cause: entry.cause,
		reason: entry.reason,
		file_count: entry.file_count,
		total_bytes: entry.total_bytes,
		sent_bytes: entry.arrived_bytes,
		expires_at: None,
		started_at: entry.started_at,
	}
}

/// Stops a job of any library: the drop may have been sent from another client.
pub(super) async fn cancel_job(ctx: &Context, job_id: Uuid) -> Result<()> {
	let mut libraries = Vec::from_iter(ctx.library_id);
	for library in ctx.list_libraries().await? {
		if !libraries.contains(&library.id) {
			libraries.push(library.id);
		}
	}
	let mut refused = anyhow::anyhow!("no library is open");
	for library in libraries {
		let ctx = ctx.clone().with_library_id(library);
		match cancel_in(&ctx, job_id).await {
			Ok(out) if out.success => return Ok(()),
			Ok(_) => refused = anyhow::anyhow!("the job did not stop"),
			Err(error) => refused = error,
		}
	}
	Err(refused)
}

async fn cancel_in(ctx: &Context, job_id: Uuid) -> Result<JobCancelOutput> {
	Ok(execute_action!(ctx, JobCancelInput::new(job_id)))
}

fn print_drop(ctx: &Context, drop: Option<&WingdropOutgoing>) {
	if matches!(ctx.format, OutputFormat::Json) {
		crate::util::output::print_json(&drop);
	}
}

/// Reports how a drop ended, and gives the exit code for it.
fn finish(ctx: &Context, drop: &WingdropOutgoing) -> Result<()> {
	print_drop(ctx, Some(drop));
	let to = &drop.device_name;
	let (code, message) = match drop.state {
		WingdropOutgoingState::Declined => (DECLINED, format!("{to} declined the files.")),
		WingdropOutgoingState::Expired => (EXPIRED, format!("Nobody answered on {to} in time.")),
		WingdropOutgoingState::Cancelled => (
			CANCELLED,
			match drop.cause {
				Some(WingdropCause::ReceiverCancelled) => format!("The drop was stopped on {to}."),
				_ => "The drop was stopped on this device.".to_string(),
			},
		),
		WingdropOutgoingState::Failed => (
			FAILED,
			format!(
				"The drop failed: {}. `wing network wingdrop history {}` lists what is missing.",
				drop.reason
					.as_deref()
					.unwrap_or("no details")
					.trim_end_matches('.'),
				drop.drop_id
			),
		),
		_ => {
			if matches!(ctx.format, OutputFormat::Human) {
				println!("{}", describe_sent(drop));
			}
			return Ok(());
		}
	};
	Err(Ending { code, message }.into())
}

/// Shows a drop on stderr: a line for each change, and a bar on a terminal.
#[derive(Default)]
struct View {
	shown: Option<WingdropOutgoingState>,
	bar: Option<ProgressBar>,
}

impl View {
	fn show(&mut self, drop: &WingdropOutgoing) {
		if self.shown != Some(drop.state) {
			self.shown = Some(drop.state);
			if let Some(bar) = self.bar.take() {
				bar.finish_and_clear();
			}
			if let Some(line) = line(drop) {
				eprintln!("{line}");
			}
			if drop.state == WingdropOutgoingState::Sending {
				let style = ProgressStyle::with_template(
					"[{bar:40.cyan/blue}] {bytes} of {total_bytes}, {bytes_per_sec}, {eta} left",
				)
				.expect("a valid template");
				// Hidden by itself when stderr is no terminal.
				self.bar = Some(ProgressBar::new(drop.total_bytes).with_style(style));
			}
		}
		if let Some(bar) = &self.bar {
			bar.set_position(drop.sent_bytes);
		}
	}
}

impl Drop for View {
	fn drop(&mut self) {
		if let Some(bar) = self.bar.take() {
			bar.finish_and_clear();
		}
	}
}

/// What to say of a drop that goes on.
fn line(drop: &WingdropOutgoing) -> Option<String> {
	let to = &drop.device_name;
	Some(match drop.state {
		WingdropOutgoingState::Offering => format!("Reaching {to}"),
		WingdropOutgoingState::Waiting => match drop.expires_at {
			Some(until) => format!("Waiting for an answer on {to}, {} left", time_left(until)),
			None => format!("Waiting for an answer on {to}"),
		},
		WingdropOutgoingState::Sending => format!(
			"Sending {}, {}",
			count(drop.file_count, "file"),
			crate::format_bytes(drop.total_bytes)
		),
		WingdropOutgoingState::Paused => format!("Paused until {to} is back"),
		_ => return None,
	})
}

/// Ctrl+C and the signal that `kill` and service managers send.
struct Signals {
	#[cfg(unix)]
	interrupt: tokio::signal::unix::Signal,
	#[cfg(unix)]
	terminate: tokio::signal::unix::Signal,
	#[cfg(windows)]
	interrupt: tokio::signal::windows::CtrlC,
}

impl Signals {
	#[cfg(unix)]
	fn new() -> std::io::Result<Self> {
		use tokio::signal::unix::{signal, SignalKind};
		Ok(Self {
			interrupt: signal(SignalKind::interrupt())?,
			terminate: signal(SignalKind::terminate())?,
		})
	}

	#[cfg(windows)]
	fn new() -> std::io::Result<Self> {
		Ok(Self {
			interrupt: tokio::signal::windows::ctrl_c()?,
		})
	}

	/// The exit code for the next signal.
	#[cfg(unix)]
	async fn recv(&mut self) -> u8 {
		tokio::select! {
			_ = self.interrupt.recv() => INTERRUPTED,
			_ = self.terminate.recv() => TERMINATED,
		}
	}

	#[cfg(windows)]
	async fn recv(&mut self) -> u8 {
		self.interrupt.recv().await;
		INTERRUPTED
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn a_timeout_needs_a_unit() {
		assert_eq!(parse_time("90s"), Ok(Duration::from_secs(90)));
		assert_eq!(parse_time("5m"), Ok(Duration::from_secs(300)));
		assert_eq!(parse_time("2h"), Ok(Duration::from_secs(7200)));
		for wrong in ["", "5", "m", "0s", "-1s", "1.5h", "5d", "5 m", "5min"] {
			assert!(parse_time(wrong).is_err(), "{wrong}");
		}
	}
}
