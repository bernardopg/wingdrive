// A release daemon on Windows is a background program: started at login or by the app,
// it must not open a console window that stops WingDrive when closed (TAURI-019). It logs to
// daemon.log, and `wing start --foreground` still shows its output through inherited handles.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use clap::Parser;
use std::path::PathBuf;
use tokio::signal;
use wing_core::infra::daemon::address::{
	check_instance_name, default_address, instance_data_dir, Listen,
};

#[derive(Parser, Debug)]
#[command(name = "wing-daemon", version, about = "WingDrive daemon")]
struct Args {
	/// Path to wingdrive data directory
	#[arg(long)]
	data_dir: Option<PathBuf>,

	/// Daemon instance name
	#[arg(long)]
	instance: Option<String>,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
	let args = Args::parse();

	// Resolve base data directory
	// Only resolve the default when needed: it creates the production directory.
	let base_data_dir = match args.data_dir {
		Some(data_dir) => data_dir,
		None => wing_core::config::default_data_dir()?,
	};

	if let Some(instance) = &args.instance {
		check_instance_name(instance)?;
	}
	let data_dir = instance_data_dir(&base_data_dir, args.instance.as_deref());
	let listen = match args.instance {
		Some(instance) => Listen::Instance(instance),
		None => Listen::At(default_address()?),
	};

	// Set up signal handling for graceful shutdown
	let ctrl_c = async {
		signal::ctrl_c()
			.await
			.expect("failed to install Ctrl+C handler");
	};

	#[cfg(unix)]
	let terminate = async {
		signal::unix::signal(signal::unix::SignalKind::terminate())
			.expect("failed to install signal handler")
			.recv()
			.await;
	};

	#[cfg(not(unix))]
	let terminate = std::future::pending::<()>();

	let shutdown = async {
		tokio::select! {
			() = ctrl_c => tracing::info!("Received Ctrl+C"),
			() = terminate => tracing::info!("Received SIGTERM"),
		}
	};
	wing_core::infra::daemon::bootstrap::start_server_until(listen, data_dir, true, shutdown).await
}
