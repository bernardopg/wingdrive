//! `wing access`: which paired device may see what.
//!
//! The terminal version of the device page and the library page. It also answers
//! the questions that other devices ask, for a server without a screen.

use anyhow::{bail, Result};
use clap::{Args, Subcommand};
use uuid::Uuid;

use crate::context::Context;
use crate::domains::network::{find_paired_device, resolve_library};
use crate::util::prelude::*;

use wing_core::library::access::{AccessQuestion, AccessRequest, Role, StandingChoice};
use wing_core::ops::access::{
	AccessRequestsInput, AnswerAccessRequestInput, DeviceAccess, DeviceChoice, DeviceLibrary,
	DeviceRole, DevicesAccessInput, LibraryAccess, LibraryAccessInput, LibraryDevice, LibraryRole,
	ManageLibraryInput, SetDeviceAccessInput, SetDeviceAccessOutput, SetEveryPairedDeviceInput,
};
use wing_core::ops::libraries::list::{output::LibraryInfo, query::ListLibrariesInput};

#[derive(Subcommand, Debug)]
pub enum AccessCmd {
	/// Show what each paired device may see, and the questions that wait
	List {
		/// Only this paired device, by ID or name
		device: Option<String>,
	},
	/// Show who manages a library and which devices may use it
	Library {
		/// Library, by ID or name; the current library if left out
		library: Option<String>,
	},
	/// Give a paired device access to a library, or to everything
	Grant(GrantArgs),
	/// Take access back from a paired device
	Revoke(RevokeArgs),
	/// Let every device that is paired use a library, or stop that
	Everyone {
		/// What each paired device may do: viewer, editor, or off
		role: String,
		/// Library, by ID or name; the current library if left out
		#[arg(long)]
		library: Option<String>,
	},
	/// Name this computer the first manager of a library that other devices have too
	Manage(ManageArgs),
	/// Say yes to a question of another device
	Accept(AnswerArgs),
	/// Say no to a question of another device
	Refuse(AnswerArgs),
}

#[derive(serde::Serialize)]
struct AccessList {
	devices: Vec<DeviceAccess>,
	requests: Vec<AccessRequest>,
}

#[derive(Args, Debug)]
pub struct GrantArgs {
	/// Paired device, by ID or name
	pub device: String,
	/// Library, by ID or name; the current library if left out
	#[arg(long, conflicts_with = "everything")]
	pub library: Option<String>,
	/// Every library of this computer, also one that you create later
	#[arg(long)]
	pub everything: bool,
	/// What it may do: viewer reads, editor also changes
	#[arg(long, default_value = "editor")]
	pub role: Role,
	/// Allow a single-library grant to stop automatic access to future libraries
	#[arg(long, short)]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct RevokeArgs {
	/// Paired device, by ID or name
	pub device: String,
	/// Only this library, by ID or name. Without it the device sees nothing
	#[arg(long)]
	pub library: Option<String>,
	/// Do not ask
	#[arg(long, short)]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct ManageArgs {
	/// Library, by ID or name; the current library if left out
	pub library: Option<String>,
	/// Registered device that stays, by ID or name, as an editor. Can be repeated
	#[arg(long = "device")]
	pub devices: Vec<String>,
	/// Every registered device stays as an editor: these are all mine
	#[arg(long)]
	pub all: bool,
	/// Do not ask
	#[arg(long, short)]
	pub yes: bool,
}

#[derive(Args, Debug)]
pub struct AnswerArgs {
	/// Question, by ID or by the name of the device; not needed when one waits
	pub question: Option<String>,
	/// Do not ask
	#[arg(long, short)]
	pub yes: bool,
}

pub async fn run(ctx: &Context, cmd: AccessCmd) -> Result<()> {
	match cmd {
		AccessCmd::List { device } => {
			let device_id = match device {
				Some(device) => Some(find_paired_device(ctx, &device).await?),
				None => None,
			};
			let devices: Vec<DeviceAccess> =
				execute_core_query!(ctx, DevicesAccessInput { device_id });
			let mut requests = requests(ctx).await?;
			if let Some(id) = device_id {
				requests.retain(|request| request.device_id == id);
			}
			let list = AccessList { devices, requests };
			print_output!(ctx, &list, |list: &AccessList| {
				print_devices(&list.devices);
				print_requests(&list.requests);
			});
		}
		AccessCmd::Library { library } => {
			let library_id = library_id(ctx, library.as_deref()).await?;
			let access: LibraryAccess = execute_core_query!(ctx, LibraryAccessInput { library_id });
			print_output!(ctx, &access, print_library);
		}
		AccessCmd::Grant(args) => {
			let device_id = find_paired_device(ctx, &args.device).await?;
			let choice = if args.everything {
				DeviceChoice::Everything { role: args.role }
			} else {
				let library_id = library_id(ctx, args.library.as_deref()).await?;
				let current = device(ctx, device_id).await?;
				if matches!(current.choice, Some(StandingChoice::Everything(_))) {
					confirm_or_abort(
						&format!(
							"{} has access to everything. Switch to selected libraries and stop automatically sharing future libraries?",
							current.device_name
						),
						args.yes,
					)?;
				}
				with_library(&current, library_id, Some(args.role))
			};
			choose(ctx, device_id, choice).await?;
		}
		AccessCmd::Revoke(args) => {
			let device_id = find_paired_device(ctx, &args.device).await?;
			let (choice, what) = match &args.library {
				Some(library) => {
					let library_id = library_id(ctx, Some(library)).await?;
					let current = device(ctx, device_id).await?;
					let what = if matches!(current.choice, Some(StandingChoice::Everything(_))) {
						format!("the library {library} and automatic access to future libraries")
					} else {
						format!("the library {library}")
					};
					(with_library(&current, library_id, None), what)
				}
				None => (DeviceChoice::Nothing, "everything on this computer".into()),
			};
			confirm_or_abort(
				&format!(
					"Take {what} back from {}? What it copied before stays there.",
					args.device
				),
				args.yes,
			)?;
			choose(ctx, device_id, choice).await?;
		}
		AccessCmd::Everyone { role, library } => {
			let role = match role.as_str() {
				"off" => None,
				role => Some(
					role.parse::<Role>()
						.map_err(|e| anyhow::anyhow!("{e}, or off"))?,
				),
			};
			let library_id = library_id(ctx, library.as_deref()).await?;
			let access: LibraryAccess =
				execute_core_action!(ctx, SetEveryPairedDeviceInput { library_id, role });
			print_output!(ctx, &access, print_library);
		}
		AccessCmd::Manage(args) => {
			let library_id = library_id(ctx, args.library.as_deref()).await?;
			let before: LibraryAccess = execute_core_query!(ctx, LibraryAccessInput { library_id });
			let devices = pick_registered(&before, &args.devices)?;
			if !args.yes {
				print_library(&before);
			}
			confirm_or_abort(
				&format!(
					"Let this computer manage who may use {}? If it breaks, nobody can change \
					 the access until recovery is available.",
					before.library_name
				),
				args.yes,
			)?;
			let input = ManageLibraryInput {
				library_id,
				devices,
				all: args.all,
			};
			let access: LibraryAccess = execute_core_action!(ctx, input);
			print_output!(ctx, &access, |access: &LibraryAccess| {
				print_library(access);
				println!("Each of these devices asks its user once. Compare the code there.");
			});
		}
		AccessCmd::Accept(args) => answer(ctx, args, true).await?,
		AccessCmd::Refuse(args) => answer(ctx, args, false).await?,
	}
	Ok(())
}

async fn requests(ctx: &Context) -> Result<Vec<AccessRequest>> {
	let requests: Vec<AccessRequest> = execute_core_query!(ctx, AccessRequestsInput);
	Ok(requests)
}

async fn library_id(ctx: &Context, wanted: Option<&str>) -> Result<Uuid> {
	let libraries: Vec<LibraryInfo> = execute_core_query!(
		ctx,
		ListLibrariesInput {
			include_stats: false
		}
	);
	Ok(resolve_library(&libraries, wanted, ctx.library_id)?.id)
}

async fn device(ctx: &Context, device_id: Uuid) -> Result<DeviceAccess> {
	let devices: Vec<DeviceAccess> = execute_core_query!(
		ctx,
		DevicesAccessInput {
			device_id: Some(device_id)
		}
	);
	devices
		.into_iter()
		.next()
		.ok_or_else(|| anyhow::anyhow!("Device {device_id} is not paired with this one"))
}

/// The present choice with another role for one library.
///
/// The operation takes the whole list, so the other libraries keep their role.
fn with_library(current: &DeviceAccess, library: Uuid, role: Option<Role>) -> DeviceChoice {
	let mut libraries: Vec<LibraryRole> = current
		.libraries
		.iter()
		.filter(|known| known.library_id != library)
		.filter_map(|known| {
			// Keep explicit grants here. Elsewhere the core compares the requested
			// role to the effective one when reporting what it could not change.
			let keep = if known.can_change {
				known.given
			} else {
				known.role
			};
			let role = keep.filter(|role| *role < Role::Manager)?;
			Some(LibraryRole {
				library_id: known.library_id,
				role,
			})
		})
		.collect();
	libraries.extend(role.map(|role| LibraryRole {
		library_id: library,
		role,
	}));
	DeviceChoice::Libraries { libraries }
}

async fn choose(ctx: &Context, device_id: Uuid, choice: DeviceChoice) -> Result<()> {
	let out: SetDeviceAccessOutput =
		execute_core_action!(ctx, SetDeviceAccessInput { device_id, choice });
	print_output!(ctx, &out, |out: &SetDeviceAccessOutput| {
		print_devices(std::slice::from_ref(&out.access));
		for library in &out.unchanged {
			println!("Not changed: {}. {}", library.library_name, library.reason);
		}
	});
	Ok(())
}

fn pick_registered(access: &LibraryAccess, wanted: &[String]) -> Result<Vec<DeviceRole>> {
	wanted
		.iter()
		.map(|wanted| {
			let id = Uuid::parse_str(wanted).ok();
			let found: Vec<Uuid> = access
				.devices
				.iter()
				.filter(|device| !device.this_device && device.paired)
				.filter(|device| {
					device.name.eq_ignore_ascii_case(wanted)
						|| device.device_id == id && id.is_some()
				})
				.filter_map(|device| device.device_id)
				.collect();
			match found[..] {
				[device_id] => Ok(DeviceRole {
					device_id,
					role: Role::Editor,
				}),
				[] => bail!(
					"No device called '{wanted}' is registered in {} and paired with this computer",
					access.library_name
				),
				_ => bail!("Several devices are called '{wanted}'. Use the ID of one"),
			}
		})
		.collect()
}

fn pick_request(requests: Vec<AccessRequest>, wanted: Option<&str>) -> Result<AccessRequest> {
	let mut found: Vec<AccessRequest> = requests
		.into_iter()
		.filter(|request| {
			wanted.is_none_or(|wanted| {
				request.id.to_string() == wanted || request.device_name.eq_ignore_ascii_case(wanted)
			})
		})
		.collect();
	match found.len() {
		0 => bail!("No such question waits. See `wing access list`"),
		1 => Ok(found.remove(0)),
		_ => bail!("Several questions wait. Name one by its ID, see `wing access list`"),
	}
}

async fn answer(ctx: &Context, args: AnswerArgs, accept: bool) -> Result<()> {
	let request = pick_request(requests(ctx).await?, args.question.as_deref())?;
	if accept && request.question == AccessQuestion::Look {
		bail!(
			"Choose what {} may see with `wing access grant`",
			request.device_name
		);
	}
	if accept {
		confirm_or_abort(&format!("{} Accept?", describe(&request)), args.yes)?;
	}
	let input = AnswerAccessRequestInput {
		request_id: request.id,
		accept,
	};
	let out: AccessRequest = execute_core_action!(ctx, input);
	print_output!(ctx, &out, |out: &AccessRequest| {
		let word = if accept { "Accepted" } else { "Refused" };
		println!("{word}: {}", describe(out));
	});
	Ok(())
}

fn describe(request: &AccessRequest) -> String {
	let device = &request.device_name;
	match &request.question {
		AccessQuestion::Look => format!("{device} asked for your libraries and sees none."),
		AccessQuestion::Manager {
			library_name,
			code,
			replaces,
			..
		} => {
			let instead = if *replaces {
				" instead of the computer that manages it now"
			} else {
				""
			};
			format!(
				"{device} wants to manage the library {library_name}{instead}. It must show the \
				 code {code}."
			)
		}
		AccessQuestion::Library { library_name, .. } => {
			format!("{device} wants to put a copy of its library {library_name} here.")
		}
	}
}

fn describe_choice(access: &DeviceAccess) -> String {
	match access.choice {
		Some(StandingChoice::Everything(role)) => format!("everything, as {role}"),
		Some(StandingChoice::Chosen) => "only what you chose".into(),
		Some(StandingChoice::Nothing) => "nothing, only Wingdrop".into(),
		None => "nobody chose yet".into(),
	}
}

fn describe_library(library: &DeviceLibrary) -> String {
	let role = library
		.role
		.map_or("no access".into(), |role| role.to_string());
	let mut notes = Vec::new();
	if library.role.is_some() && library.given < library.role {
		notes.push("as every paired device".to_string());
	}
	match &library.manager_name {
		Some(manager) if !library.can_change => notes.push(format!("managed by {manager}")),
		_ => {}
	}
	let notes = match notes.is_empty() {
		true => String::new(),
		false => format!(" ({})", notes.join(", ")),
	};
	format!("{}: {role}{notes}", library.library_name)
}

fn print_devices(devices: &[DeviceAccess]) {
	if devices.is_empty() {
		println!("No device is paired with this one.");
	}
	for device in devices {
		println!(
			"{}  {} ({})",
			device.device_id,
			device.device_name,
			describe_choice(device)
		);
		for library in &device.libraries {
			println!("  {}", describe_library(library));
		}
	}
}

fn print_library(access: &LibraryAccess) {
	println!("{}  {}", access.library_id, access.library_name);
	match (&access.manager_name, access.managed_here) {
		(_, true) => println!("  Managed by this computer"),
		(Some(manager), _) => println!("  Managed by {manager}"),
		(None, _) => println!("  Nobody manages it yet. See `wing access manage --help`"),
	}
	if let Some(code) = &access.code {
		println!("  Code: {code}");
	}
	if let Some(role) = access.every_paired_device {
		println!("  Every paired device: {role}");
	}
	for device in &access.devices {
		print_library_device(device);
	}
}

fn print_library_device(device: &LibraryDevice) {
	let role = device
		.role
		.map_or("no access".into(), |role| role.to_string());
	let note = match device {
		device if device.this_device => " (this device)",
		device if !device.paired => " (not paired with this device)",
		_ => "",
	};
	let kind = device.kind.as_deref().unwrap_or("unknown device");
	let joined = device
		.joined_at
		.map_or(String::new(), |at| format!(", joined {at}"));
	println!("  {}{note}: {role}, {kind}{joined}", device.name);
}

fn print_requests(requests: &[AccessRequest]) {
	for request in requests {
		println!("Waiting {}: {}", request.id, describe(request));
	}
}

#[cfg(test)]
mod tests;
