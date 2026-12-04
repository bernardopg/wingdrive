//! `wing adapters`: the adapter store from the command line.

use anyhow::Result;
use clap::{Args, Subcommand};

use crate::context::Context;
use crate::util::confirm::confirm_or_abort;
use crate::util::prelude::*;

use std::path::PathBuf;

use wing_core::ops::adapters::store::{
	AdapterLockInput, AdapterLockOutput, AddRegistryInput, InstallAdapterInput,
	InstallAdapterOutput, ListRegistriesInput, ListStoreInput, RefreshStoreInput,
	RegistryChangeOutput, RegistryInfo, RemoveAdapterInput, RemoveAdapterOutput,
	RemoveRegistryInput, RestoreAdaptersInput, RestoreAdaptersOutput, RestoreOutcome,
	RestoreResult, StoreCard, StoreListing, StorePermissions,
};

#[derive(Subcommand, Debug)]
pub enum AdaptersCmd {
	/// Download the newest signed index and list every adapter in the store
	Browse,
	/// List adapters from the last downloaded index, without the network
	List,
	/// Installed adapters that have an update or a revoked version
	Outdated,
	/// Install an adapter from the store
	Install(InstallArgs),
	/// Update one adapter, or all of them with --all
	Update(UpdateArgs),
	/// Remove an installed adapter from every library
	Remove(RemoveArgs),
	/// Print the lockfile of the installed adapters, or write it to a file
	Lock(LockArgs),
	/// Install the adapters of a lockfile written by `wing adapters lock`
	Restore(RestoreArgs),
	/// Extra registries, each with its own signing key (none by default)
	#[command(subcommand)]
	Registry(RegistryCmd),
}

#[derive(Args, Debug)]
pub struct LockArgs {
	/// Write the lockfile here instead of printing it
	#[arg(long, short = 'o')]
	pub output: Option<PathBuf>,
}

#[derive(Args, Debug)]
pub struct RestoreArgs {
	/// Lockfile from `wing adapters lock`; `-` reads standard input
	pub file: PathBuf,
	/// Install the published version when the locked one is no longer served
	#[arg(long)]
	pub allow_newer: bool,
	/// Accept the permissions the adapters ask for without asking
	#[arg(long, short = 'y')]
	pub yes: bool,
	/// Only show what would be installed
	#[arg(long)]
	pub dry_run: bool,
}

#[derive(Subcommand, Debug)]
pub enum RegistryCmd {
	/// List the extra registries
	List,
	/// Add a registry by the URL of its index.json and its minisign public key
	Add(RegistryAddArgs),
	/// Remove a registry; adapters installed from it must be removed first
	Remove(RegistryRemoveArgs),
}

#[derive(Args, Debug)]
pub struct RegistryAddArgs {
	/// Short name shown on store cards: lowercase letters, digits and dashes
	pub name: String,
	/// URL of its index.json (https, or http on this machine)
	pub url: String,
	/// Its minisign public key: the base64 line, or @path to a .pub file
	#[arg(long)]
	pub key: String,
	/// Do not ask for confirmation
	#[arg(long, short = 'y')]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct RegistryRemoveArgs {
	pub name: String,
	/// Do not ask for confirmation
	#[arg(long, short = 'y')]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct InstallArgs {
	/// Adapter id, as `wing adapters browse` shows it
	pub id: String,
	/// Accept the permissions the adapter asks for without asking
	#[arg(long, short = 'y')]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct UpdateArgs {
	/// Adapter id; leave out with --all
	pub id: Option<String>,
	/// Update every adapter with an update
	#[arg(long)]
	pub all: bool,
	/// Accept new permissions without asking
	#[arg(long, short = 'y')]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct RemoveArgs {
	pub id: String,
	/// Do not ask for confirmation
	#[arg(long, short = 'y')]
	pub yes: bool,
}

fn permissions_text(p: &StorePermissions) -> String {
	let mut parts = Vec::new();
	for (label, items) in [
		("reads", &p.read),
		("network", &p.network),
		("secrets", &p.secrets),
		("runs", &p.tools),
	] {
		if !items.is_empty() {
			parts.push(format!("{label}: {}", items.join(", ")));
		}
	}
	if parts.is_empty() {
		"no special permissions".to_string()
	} else {
		parts.join("; ")
	}
}

/// The adapter half of `wing update`: the same check and list as `wing adapters outdated`.
pub async fn report_updates(ctx: &Context) -> Result<()> {
	let listing: StoreListing = execute_core_action!(ctx, RefreshStoreInput {});
	println!("Adapters:");
	print_cards(&listing, true);
	Ok(())
}

fn print_cards(listing: &StoreListing, only_outdated: bool) {
	let Some(sequence) = listing.sequence else {
		println!("No index yet. Run `wing adapters browse` to download it.");
		return;
	};
	let cards: Vec<&StoreCard> = listing
		.adapters
		.iter()
		.filter(|c| !only_outdated || c.update_available)
		.collect();
	if cards.is_empty() {
		println!(
			"{} (index {sequence})",
			if only_outdated {
				"Everything is up to date"
			} else {
				"The store has no adapters yet"
			}
		);
		return;
	}
	for card in cards {
		let state = match (
			&card.installed_version,
			card.update_available,
			&card.revoked_reason,
		) {
			(Some(v), _, Some(reason)) => format!("installed {v}, REVOKED: {reason}"),
			(Some(v), true, None) => format!("installed {v}, update to {}", card.version),
			(Some(v), false, None) => format!("installed {v}"),
			(None, _, _) => format!("available {}", card.version),
		};
		let trust = match &card.registry {
			Some(registry) => format!("{}, from {registry}", card.trust),
			None => card.trust.clone(),
		};
		println!("{} ({}) [{trust}] {}", card.name, card.id, state);
		println!("    {}", card.summary);
		println!("    {}", permissions_text(&card.permissions));
		if !card.supported_here {
			println!("    does not run on this system");
		} else if !card.runtime_available {
			println!("    needs Python 3, which is not installed");
		}
	}
	println!("Index {sequence}");
}

async fn install(ctx: &Context, card: &StoreCard, yes: bool) -> Result<InstallAdapterOutput> {
	let has_permissions = !permissions_text(&card.permissions).starts_with("no special");
	let asks = card.installed_version.is_none() || card.update_needs_consent;
	if has_permissions && asks {
		println!(
			"{} asks for: {}",
			card.name,
			permissions_text(&card.permissions)
		);
		confirm_or_abort("Allow these permissions?", yes)?;
	}
	let input = InstallAdapterInput {
		id: card.id.clone(),
		accept_permissions: has_permissions && asks,
	};
	let out: InstallAdapterOutput = execute_core_action!(ctx, input);
	Ok(out)
}

/// The key given to `wing adapters registry add --key`: inline, or read from `@path`.
fn read_key(key: &str) -> Result<String> {
	match key.strip_prefix('@') {
		Some(path) => std::fs::read_to_string(path)
			.map_err(|e| anyhow::anyhow!("cannot read the key file {path}: {e}")),
		None => Ok(key.to_string()),
	}
}

fn read_lockfile(file: &std::path::Path) -> Result<String> {
	if file.as_os_str() == "-" {
		let mut text = String::new();
		std::io::Read::read_to_string(&mut std::io::stdin(), &mut text)?;
		return Ok(text);
	}
	std::fs::read_to_string(file)
		.map_err(|e| anyhow::anyhow!("cannot read {}: {e}", file.display()))
}

fn outcome_text(result: &RestoreResult) -> String {
	let version = result.version.as_deref().unwrap_or(&result.locked_version);
	let text = match result.outcome {
		RestoreOutcome::Installed => format!("installed {version}"),
		RestoreOutcome::WouldInstall => format!("would install {version}"),
		RestoreOutcome::AlreadyInstalled => format!("already installed ({version})"),
		RestoreOutcome::NewerAvailable => {
			format!("only {version} is published; pass --allow-newer to install it")
		}
		RestoreOutcome::Unavailable => "cannot be restored".to_string(),
		RestoreOutcome::Failed => "failed".to_string(),
	};
	match &result.message {
		Some(message) if result.outcome != RestoreOutcome::NewerAvailable => {
			format!("{text}: {message}")
		}
		_ => text,
	}
}

fn print_restore(output: &RestoreAdaptersOutput) {
	if output.results.is_empty() {
		println!("The lockfile lists no adapters");
	}
	for result in &output.results {
		println!(
			"{} {}: {}",
			result.id,
			result.locked_version,
			outcome_text(result)
		);
	}
}

fn print_registries(registries: &[RegistryInfo]) {
	if registries.is_empty() {
		println!("No extra registries. Only the official registry is used.");
		return;
	}
	for registry in registries {
		let state = match registry.sequence {
			Some(sequence) => format!("index {sequence}, {} adapters", registry.adapters),
			None => "not fetched yet".to_string(),
		};
		println!("{} {} ({state})", registry.name, registry.url);
		println!("    key {}", registry.public_key);
	}
}

async fn restore(ctx: &Context, args: RestoreArgs) -> Result<()> {
	let lockfile = read_lockfile(&args.file)?;
	let plan: RestoreAdaptersOutput = execute_core_action!(
		ctx,
		RestoreAdaptersInput {
			lockfile: lockfile.clone(),
			accept_permissions: false,
			allow_newer: args.allow_newer,
			dry_run: true,
		}
	);
	if args.dry_run {
		print_output!(ctx, &plan, print_restore);
		return Ok(());
	}
	let asking: Vec<&RestoreResult> = plan
		.results
		.iter()
		.filter(|r| r.outcome == RestoreOutcome::WouldInstall)
		.filter(|r| !permissions_text(&r.permissions).starts_with("no special"))
		.collect();
	for result in &asking {
		println!(
			"{} asks for: {}",
			result.id,
			permissions_text(&result.permissions)
		);
	}
	if !asking.is_empty() {
		confirm_or_abort("Allow these permissions?", args.yes)?;
	}
	let output: RestoreAdaptersOutput = execute_core_action!(
		ctx,
		RestoreAdaptersInput {
			lockfile,
			accept_permissions: !asking.is_empty(),
			allow_newer: args.allow_newer,
			dry_run: false,
		}
	);
	print_output!(ctx, &output, print_restore);
	if output
		.results
		.iter()
		.any(|r| r.outcome == RestoreOutcome::Failed)
	{
		anyhow::bail!("some adapters could not be installed");
	}
	Ok(())
}

pub async fn run(ctx: &Context, cmd: AdaptersCmd) -> Result<()> {
	match cmd {
		AdaptersCmd::Browse => {
			let listing: StoreListing = execute_core_action!(ctx, RefreshStoreInput {});
			print_output!(ctx, &listing, |l: &StoreListing| print_cards(l, false));
		}
		AdaptersCmd::List => {
			let listing: StoreListing = execute_core_query!(ctx, ListStoreInput {});
			print_output!(ctx, &listing, |l: &StoreListing| print_cards(l, false));
		}
		AdaptersCmd::Outdated => {
			let listing: StoreListing = execute_core_action!(ctx, RefreshStoreInput {});
			print_output!(ctx, &listing, |l: &StoreListing| print_cards(l, true));
		}
		AdaptersCmd::Install(args) => {
			let listing: StoreListing = execute_core_action!(ctx, RefreshStoreInput {});
			let card = listing
				.adapters
				.iter()
				.find(|c| c.id == args.id)
				.ok_or_else(|| anyhow::anyhow!("{} is not in the adapter store", args.id))?;
			let out = install(ctx, card, args.yes).await?;
			print_output!(
				ctx,
				&out,
				|o: &InstallAdapterOutput| match &o.previous_version {
					Some(previous) => println!("Updated {} from {previous} to {}", o.id, o.version),
					None => println!("Installed {} {}", o.id, o.version),
				}
			);
		}
		AdaptersCmd::Update(args) => {
			let listing: StoreListing = execute_core_action!(ctx, RefreshStoreInput {});
			let targets: Vec<&StoreCard> = listing
				.adapters
				.iter()
				.filter(|c| c.update_available)
				.filter(|c| args.all || args.id.as_deref() == Some(c.id.as_str()))
				.collect();
			if !args.all && args.id.is_none() {
				anyhow::bail!("Name an adapter or pass --all");
			}
			if targets.is_empty() {
				println!("Nothing to update");
			}
			for card in targets {
				let out = install(ctx, card, args.yes).await?;
				println!(
					"Updated {} from {} to {}",
					out.id,
					out.previous_version.as_deref().unwrap_or("?"),
					out.version
				);
			}
		}
		AdaptersCmd::Remove(args) => {
			confirm_or_abort(&format!("Remove {} from every library?", args.id), args.yes)?;
			let out: RemoveAdapterOutput =
				execute_core_action!(ctx, RemoveAdapterInput { id: args.id });
			print_output!(ctx, &out, |o: &RemoveAdapterOutput| println!(
				"Removed {}",
				o.id
			));
		}
		AdaptersCmd::Lock(args) => {
			let out: AdapterLockOutput = execute_core_query!(ctx, AdapterLockInput {});
			match args.output {
				Some(path) => {
					std::fs::write(&path, format!("{}\n", out.lockfile))
						.map_err(|e| anyhow::anyhow!("cannot write {}: {e}", path.display()))?;
					println!("Wrote {} adapters to {}", out.adapters, path.display());
				}
				None => println!("{}", out.lockfile),
			}
		}
		AdaptersCmd::Restore(args) => restore(ctx, args).await?,
		AdaptersCmd::Registry(RegistryCmd::List) => {
			let registries: Vec<RegistryInfo> = execute_core_query!(ctx, ListRegistriesInput {});
			print_output!(ctx, &registries, |r: &Vec<RegistryInfo>| print_registries(
				r
			));
		}
		AdaptersCmd::Registry(RegistryCmd::Add(args)) => {
			println!(
				"Adapters from {} are not reviewed by the WingDrive registry. They are shown as \
				 community adapters and run in the same sandbox.",
				args.name
			);
			confirm_or_abort(&format!("Add the registry {}?", args.name), args.yes)?;
			let input = AddRegistryInput {
				name: args.name,
				url: args.url,
				public_key: read_key(&args.key)?,
			};
			let out: RegistryChangeOutput = execute_core_action!(ctx, input);
			print_output!(ctx, &out, |o: &RegistryChangeOutput| println!(
				"Added {}. Run `wing adapters browse` to fetch its index.",
				o.name
			));
		}
		AdaptersCmd::Registry(RegistryCmd::Remove(args)) => {
			confirm_or_abort(&format!("Remove the registry {}?", args.name), args.yes)?;
			let out: RegistryChangeOutput =
				execute_core_action!(ctx, RemoveRegistryInput { name: args.name });
			print_output!(ctx, &out, |o: &RegistryChangeOutput| println!(
				"Removed {}",
				o.name
			));
		}
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn result(outcome: RestoreOutcome, message: Option<&str>) -> RestoreResult {
		RestoreResult {
			id: "notes".into(),
			locked_version: "1.0.0".into(),
			outcome,
			version: Some("1.1.0".into()),
			message: message.map(str::to_owned),
			permissions: StorePermissions::default(),
			registry: None,
		}
	}

	#[test]
	fn restore_outcomes_read_as_sentences() {
		assert_eq!(
			outcome_text(&result(RestoreOutcome::Installed, None)),
			"installed 1.1.0"
		);
		assert_eq!(
			outcome_text(&result(
				RestoreOutcome::WouldInstall,
				Some("1.0.0 replaced by 1.1.0")
			)),
			"would install 1.1.0: 1.0.0 replaced by 1.1.0"
		);
		assert_eq!(
			outcome_text(&result(RestoreOutcome::AlreadyInstalled, None)),
			"already installed (1.1.0)"
		);
		assert_eq!(
			outcome_text(&result(RestoreOutcome::NewerAvailable, Some("ignored"))),
			"only 1.1.0 is published; pass --allow-newer to install it"
		);
		let mut gone = result(RestoreOutcome::Unavailable, Some("not published"));
		gone.version = None;
		assert_eq!(outcome_text(&gone), "cannot be restored: not published");
		assert_eq!(
			outcome_text(&result(RestoreOutcome::Failed, Some("disk full"))),
			"failed: disk full"
		);
	}

	#[test]
	fn keys_and_lockfiles_are_read_from_files() {
		let dir = tempfile::tempdir().unwrap();
		let key = dir.path().join("local.pub");
		std::fs::write(&key, "untrusted comment: k\nRWabc\n").unwrap();
		assert_eq!(read_key("RWabc").unwrap(), "RWabc");
		assert!(read_key(&format!("@{}", key.display()))
			.unwrap()
			.contains("RWabc"));
		assert!(read_key("@/nonexistent/key.pub")
			.unwrap_err()
			.to_string()
			.contains("cannot read the key file"));
		let lock = dir.path().join("adapters.lock.json");
		std::fs::write(&lock, "{}").unwrap();
		assert_eq!(read_lockfile(&lock).unwrap(), "{}");
		assert!(read_lockfile(&dir.path().join("missing.json"))
			.unwrap_err()
			.to_string()
			.contains("cannot read"));
	}

	#[test]
	fn permissions_text_lists_only_requested_permissions() {
		let mut permissions = StorePermissions {
			read: vec![],
			network: vec![],
			secrets: vec![],
			tools: vec![],
		};
		assert_eq!(permissions_text(&permissions), "no special permissions");
		permissions.read = vec!["one".into(), "two".into()];
		permissions.tools = vec!["python".into()];
		assert_eq!(
			permissions_text(&permissions),
			"reads: one, two; runs: python"
		);
	}
}
