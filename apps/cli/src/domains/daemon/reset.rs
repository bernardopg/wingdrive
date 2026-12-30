//! # Ending a daemon and deleting its data
//!
//! `wing stop --reset` and `wing restart --reset` delete the data of one instance and nothing
//! else. Nothing is deleted before the daemon has ended, because it writes its libraries and
//! settings until then, and while the data goes no other daemon can start on the folder.
//!
//! A daemon of version 3.20 or earlier has no lock on its folder, so it is known by the databases
//! that it keeps open. One that starts while its data goes cannot be kept away.

use std::{
	io::ErrorKind,
	path::{Path, PathBuf},
	time::{Duration, Instant},
};

use anyhow::{bail, Context as _, Result};
use tokio::time::timeout;
use wing_core::{
	common::utils::strip_windows_extended_prefix,
	infra::daemon::address::{find_daemon, instance_data_dir, Hold, HoldError, INSTANCES_DIR},
	library::reset::Remaining,
	ops::core::reset::data::{open_database, own_data, remove_data, Outcome},
};

use crate::util::confirm::confirm_or_abort;

/// How long the daemon may take to end, unless `--timeout` says otherwise. It lets running jobs
/// pause and closes every library.
pub const PATIENCE: &str = "60s";

/// As people know it: `instance "dev"`.
fn name_of(instance: Option<&str>) -> String {
	instance.map_or_else(
		|| "the default instance".to_string(),
		|instance| format!("instance \"{instance}\""),
	)
}

/// The folder of the instance as it is on the disk, or `None` when there is none.
///
/// `base` can be a link, because somebody passed it. Below it a link leads out of the data
/// folder, to files that need not be WingDrive's.
fn folder_of(base: &Path, instance: Option<&str>) -> Result<Option<PathBuf>> {
	let base = match base.canonicalize().map(strip_windows_extended_prefix) {
		Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
		result => result.with_context(|| format!("Cannot open {}", base.display()))?,
	};
	let folder = instance_data_dir(&base, instance);
	let below = instance.map(|_| [base.join(INSTANCES_DIR), folder.clone()]);
	for path in below.into_iter().flatten() {
		match path.symlink_metadata() {
			Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
			Err(error) => {
				return Err(error).with_context(|| format!("Cannot open {}", path.display()))
			}
			Ok(metadata) if metadata.is_symlink() => bail!(
				"{} is a link to {}, so the data of {} is outside {}. Nothing was deleted. \
				 To delete it, pass that folder with --data-dir and leave out --instance.",
				path.display(),
				std::fs::read_link(&path).unwrap_or_default().display(),
				name_of(instance),
				base.display()
			),
			Ok(_) => {}
		}
	}
	Ok(Some(folder))
}

/// Asks, ends the daemon of the instance and deletes its data.
///
/// Fails without having deleted anything when the daemon does not end within `limit`.
pub async fn reset(base: &Path, instance: Option<&str>, limit: Duration) -> Result<()> {
	let name = name_of(instance);
	let Some(folder) = folder_of(base, instance)? else {
		println!(
			"There is no data of {name}: {} does not exist.",
			instance_data_dir(base, instance).display()
		);
		return Ok(());
	};
	confirm_or_abort(&question(&name, &folder), false)?;

	println!("Stopping the daemon of {name}...");
	let address = find_daemon(&folder, instance)
		.await
		.map_err(anyhow::Error::msg)?;
	let deadline = Instant::now() + limit;
	match address {
		Some(address) => {
			// One that is just starting or ending does not answer. The lock tells when it is gone.
			match timeout(limit, crate::request_shutdown(Some(address))).await {
				Ok(Ok(())) => println!("Waiting until the daemon has ended..."),
				Ok(Err(error)) => println!("The daemon did not answer: {error}"),
				Err(_) => println!("The daemon did not answer."),
			}
		}
		None => println!("It is not running."),
	}
	let hold = wait_for_the_end(&folder, deadline.saturating_duration_since(Instant::now()))
		.await
		.context("Nothing was deleted")?;

	println!("Deleting the data in {}", folder.display());
	let (outcomes, libraries) = remove_data(&hold).await;
	drop(hold);
	report(&outcomes, &libraries)
}

fn question(name: &str, folder: &Path) -> String {
	let own = own_data(folder);
	let what = if own.is_empty() {
		"There is nothing to delete yet.".to_string()
	} else {
		format!("It deletes {}.", own.join(", "))
	};
	format!(
		"This permanently deletes the WingDrive data of {name} in {}\n{what}\n\
		 Libraries, settings and pairings cannot be restored. Other files and other instances stay. \
		 Are you sure?",
		folder.display()
	)
}

/// Waits until no daemon uses `folder`, and keeps the next one away from it.
pub async fn wait_for_the_end(folder: &Path, limit: Duration) -> Result<Hold, HoldError> {
	let deadline = Instant::now() + limit;
	let hold = Hold::take(folder, limit).await?;
	loop {
		let looked_in = folder.to_path_buf();
		let open = tokio::task::spawn_blocking(move || open_database(&looked_in))
			.await
			.unwrap_or_else(|_| Some(folder.to_path_buf()));
		match open {
			None => return Ok(hold),
			Some(_) if Instant::now() < deadline => {
				tokio::time::sleep(Duration::from_millis(100)).await;
			}
			Some(_) => {
				return Err(HoldError::InUse {
					data_dir: folder.to_path_buf(),
					process_id: None,
				})
			}
		}
	}
}

fn report(outcomes: &[(String, Outcome)], libraries: &Remaining) -> Result<()> {
	let mut failures: Vec<_> = libraries
		.failed
		.iter()
		.map(|(path, error)| format!("{}: {error}", path.display()))
		.collect();
	for (name, outcome) in outcomes {
		match outcome {
			Outcome::Removed => println!("   Removed: {name}"),
			Outcome::Unlinked(target) => println!(
				"   Removed: {name}, a link. What it leads to is still in {}",
				target.display()
			),
			Outcome::Failed(error) => failures.push(format!("{name}: {error}")),
		}
	}
	if !libraries.in_use.is_empty() {
		println!(
			"   Kept, because another WingDrive has them open: {}",
			libraries.in_use.join(", ")
		);
	}
	if !failures.is_empty() {
		bail!(
			"The reset is not complete. Could not remove:\n  {}",
			failures.join("\n  ")
		);
	}
	if outcomes.is_empty() && libraries.is_empty() {
		println!("There was no WingDrive data to delete.");
	} else {
		println!("Reset complete.");
	}
	Ok(())
}
