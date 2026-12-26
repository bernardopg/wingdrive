//! Test Extension
//!
//! Demonstrates the WingDrive extension SDK using procedural macros to simplify
//! extension development by abstracting FFI and state management details.

use wingdrive_sdk::prelude::*;
use wingdrive_sdk::{extension, job};

// Extension Definition
// The #[extension] macro generates plugin_init() and plugin_cleanup().
// List jobs in the jobs parameter for automatic registration.

#[extension(
	id = "test-extension",
	name = "Test Extension",
	version = "0.1.0",
	jobs = [test_counter, count_words, list_folder],
)]
struct TestExtension;

// Job State Definition
// State is automatically serialized/deserialized for checkpointing. Keep it small:
// every checkpoint writes all of it.

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
pub struct CounterState {
	pub current: u32,
	pub target: u32,
	/// Makes the job fail when it reaches this number, to show how errors arrive.
	pub fail_at: Option<u32>,
	/// The same for a panic.
	pub panic_at: Option<u32>,
}

// Job Implementation
// The #[job] macro handles FFI bindings, serialization, and error handling.
// The name parameter enables automatic registration (extension-id:name format).

#[job(name = "counter")]
fn test_counter(ctx: &JobContext, state: &mut CounterState) -> Result<()> {
	ctx.log(&format!(
		"Starting counter (current: {}, target: {})",
		state.current, state.target
	));

	while state.current < state.target {
		// The state is saved when a job returns this error, so a paused counter
		// continues from the same number.
		if ctx.check_interrupt_sync() {
			return Err(Error::Interrupted);
		}

		// Process work unit
		state.current += 1;
		if state.fail_at == Some(state.current) {
			return Err(Error::OperationFailed(format!(
				"cannot count {}",
				state.current
			)));
		}
		if state.panic_at == Some(state.current) {
			panic!("panicked at {}", state.current);
		}

		// Update progress reporting
		let progress = state.current as f32 / state.target as f32;
		ctx.report_progress(
			progress,
			&format!("Counted {}/{}", state.current, state.target),
		);

		// Track processed items
		ctx.increment_items(1);

		// Periodic checkpoint, so that a crash loses little work
		if state.current % 10 == 0 {
			ctx.checkpoint(state)?;
		}
	}

	ctx.log(&format!("Completed counting to {}", state.target));

	Ok(())
}

// Reading Files
// Paths go into the state of the job. The user has to give the extension access to them.
// A job function can be async, as long as it only awaits the SDK.

#[derive(Serialize, Deserialize, Default)]
pub struct PathState {
	pub path: String,
}

#[job(name = "count_words")]
async fn count_words(ctx: &JobContext, state: &mut PathState) -> Result<()> {
	ctx.check_interrupt().await?;
	let content = ctx.vdfs().read_file(&state.path)?;
	ctx.increment_bytes(content.len() as u64);
	let words = String::from_utf8_lossy(&content).split_whitespace().count();
	ctx.report_progress(1.0, &format!("{words} words"));
	Ok(())
}

#[job(name = "list_folder")]
fn list_folder(ctx: &JobContext, state: &mut PathState) -> Result<()> {
	let names: Vec<_> = ctx
		.vdfs()
		.list_directory(&state.path)?
		.into_iter()
		.map(|entry| entry.name)
		.collect();
	ctx.report_progress(1.0, &names.join(", "));
	Ok(())
}
