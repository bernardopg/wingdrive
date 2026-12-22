//! # Nearby Wingdrop
//! Each transfer runs in the bundled CLI. Only the Wingdrop window can answer
//! its prompt, and the native file picker controls the path passed to the CLI.

use std::{net::Ipv4Addr, path::PathBuf, process::Stdio, sync::Mutex};

use tauri::{ipc::Channel, Runtime, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;
use tokio::{
	io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
	process::Command,
	sync::mpsc,
};

#[derive(Default)]
pub struct Nearby(Mutex<Option<mpsc::Sender<String>>>);

impl Nearby {
	pub fn close(&self) {
		if let Ok(mut active) = self.0.lock() {
			if let Some(sender) = active.take() {
				let _ = sender.try_send("cancel".into());
			}
		}
	}
}

fn check_window(label: &str) -> Result<(), String> {
	if label == "wingdrop" {
		Ok(())
	} else {
		Err("window".into())
	}
}

#[tauri::command]
pub async fn nearby_networks<R: Runtime>(
	window: WebviewWindow<R>,
) -> Result<Vec<(String, String)>, String> {
	check_window(window.label())?;
	tauri::async_runtime::spawn_blocking(|| {
		let mut networks = netdev::get_interfaces();
		networks.sort_by_key(|i| (!i.default, !i.is_physical()));
		let mut result = Vec::new();
		for iface in networks.iter().filter(|i| i.is_up()) {
			for ip in iface.ipv4_addrs().into_iter().filter(Ipv4Addr::is_private) {
				result.push((
					ip.to_string(),
					iface.friendly_name.as_ref().unwrap_or(&iface.name).clone(),
				));
			}
		}
		result
	})
	.await
	.map_err(|_| "network".into())
}

#[tauri::command]
pub fn nearby_answer<R: Runtime>(
	window: WebviewWindow<R>,
	state: State<'_, Nearby>,
	answer: String,
) -> Result<(), String> {
	check_window(window.label())?;
	let is_code = answer.len() == 16 && answer.bytes().all(|c| c.is_ascii_hexdigit());
	if !is_code && !matches!(answer.as_str(), "cancel" | "decline") {
		return Err("code".into());
	}
	state
		.0
		.lock()
		.map_err(|_| "busy")?
		.as_ref()
		.ok_or("closed")?
		.try_send(answer)
		.map_err(|_| "closed".into())
}

fn binary() -> Result<PathBuf, String> {
	let exe = std::env::current_exe().map_err(|_| "binary")?;
	binary_in(exe.parent().ok_or("binary")?)
}

fn binary_in(dir: &std::path::Path) -> Result<PathBuf, String> {
	let suffix = std::env::consts::EXE_SUFFIX;
	let plain = dir.join(format!("wing{suffix}"));
	let bundled = dir.join(format!("wing-{}{suffix}", env!("WING_TARGET_TRIPLE")));
	let paths = if cfg!(debug_assertions) {
		[plain, bundled]
	} else {
		[bundled, plain]
	};
	paths
		.into_iter()
		.find(|p| p.is_file())
		.ok_or_else(|| "binary".into())
}

#[tauri::command]
pub async fn nearby_start<R: Runtime>(
	window: WebviewWindow<R>,
	state: State<'_, Nearby>,
	bind: Ipv4Addr,
	invite: Option<String>,
	title: String,
	events: Channel<Vec<String>>,
) -> Result<(), String> {
	check_window(window.label())?;
	if !bind.is_private() {
		return Err("network".into());
	}
	if invite
		.as_ref()
		.is_some_and(|i| i.len() > 96 || i.starts_with('-'))
	{
		return Err("invite".into());
	}
	let sending = invite.is_some();
	start_session(&state, bind, invite, events, move || {
		let picker = window.dialog().file().set_title(title);
		if sending {
			picker.blocking_pick_file()
		} else {
			picker.blocking_save_file()
		}
	})
	.await
}

async fn start_session(
	state: &Nearby,
	bind: Ipv4Addr,
	invite: Option<String>,
	events: Channel<Vec<String>>,
	pick: impl FnOnce() -> Option<tauri_plugin_dialog::FilePath> + Send + 'static,
) -> Result<(), String> {
	let (sender, rx) = mpsc::channel(2);
	{
		let mut active = state.0.lock().map_err(|_| "busy")?;
		if active.is_some() {
			return Err("busy".into());
		}
		*active = Some(sender.clone());
	}
	let result = transfer(bind, invite, events, rx, pick).await;
	let mut active = state.0.lock().map_err(|_| "busy")?;
	if active.as_ref().is_some_and(|a| a.same_channel(&sender)) {
		active.take();
	}
	result
}

async fn transfer(
	bind: Ipv4Addr,
	invite: Option<String>,
	events: Channel<Vec<String>>,
	controls: mpsc::Receiver<String>,
	pick: impl FnOnce() -> Option<tauri_plugin_dialog::FilePath> + Send + 'static,
) -> Result<(), String> {
	let chosen = tauri::async_runtime::spawn_blocking(pick)
		.await
		.map_err(|_| "picker")?;
	let Some(chosen) = chosen else {
		return events
			.send(vec!["cancelled".into()])
			.map_err(|_| "closed".into());
	};
	let path = chosen.into_path().map_err(|_| "path")?;
	if !path.is_absolute() {
		return Err("path".into());
	}
	events
		.send(vec!["file".into(), path.to_string_lossy().into_owned()])
		.map_err(|_| "closed")?;
	run_cli(
		Command::new(binary()?),
		bind,
		invite,
		path,
		events,
		controls,
	)
	.await
}

async fn run_cli(
	mut cmd: Command,
	bind: Ipv4Addr,
	invite: Option<String>,
	path: PathBuf,
	events: Channel<Vec<String>>,
	mut controls: mpsc::Receiver<String>,
) -> Result<(), String> {
	#[cfg(windows)]
	cmd.creation_flags(0x08000000);
	cmd.args(["--format", "json", "network", "nearby"]);
	if let Some(invite) = invite {
		cmd.arg("send")
			.arg("--bind")
			.arg(bind.to_string())
			.arg("--")
			.arg(invite)
			.arg(path);
	} else {
		cmd.arg("receive")
			.arg("--bind")
			.arg(bind.to_string())
			.arg("--output")
			.arg(path);
	}
	let mut child = cmd
		.stdin(Stdio::piped())
		.stdout(Stdio::piped())
		.stderr(Stdio::null())
		.kill_on_drop(true)
		.spawn()
		.map_err(|_| "binary")?;
	let mut input = child.stdin.take().ok_or("stdin")?;
	let mut lines = BufReader::new(child.stdout.take().ok_or("stdout")?).lines();
	let mut final_event = None;
	loop {
		tokio::select! {
			Some(mut value) = controls.recv() => {
				value.push('\n');
				// A closed stdin can race the last status on stdout.
				let _ = input.write_all(value.as_bytes()).await;
			}
			line = lines.next_line() => {
				let Some(line) = line.map_err(|_| "read")? else { break };
				let data: Vec<String> = serde_json::from_str(&line).map_err(|_| "protocol")?;
				if data.len() == 1 {
					final_event = Some(data);
				} else {
					events.send(data).map_err(|_| "closed")?;
				}
			}
		}
	}
	child.wait().await.map_err(|_| "wait")?;
	events
		.send(final_event.ok_or("protocol")?)
		.map_err(|_| "closed".into())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn bundled_cli_is_used_when_plain_binary_is_missing() {
		let dir = tempfile::tempdir().unwrap();
		assert_eq!(binary_in(dir.path()).unwrap_err(), "binary");
		let bundled = dir.path().join(format!(
			"wing-{}{}",
			env!("WING_TARGET_TRIPLE"),
			std::env::consts::EXE_SUFFIX
		));
		std::fs::write(&bundled, []).unwrap();
		assert_eq!(binary_in(dir.path()).unwrap(), bundled);
	}

	#[cfg(unix)]
	#[tokio::test]
	async fn cli_bridge_forwards_answers_and_reports_protocol_errors() {
		use tauri::ipc::InvokeResponseBody;
		let dir = tempfile::tempdir().unwrap();
		let path = dir.path().join("a file");
		let bind = Ipv4Addr::new(10, 0, 0, 1);
		for invite in [None, Some("invitation".to_string())] {
			let mut cmd = Command::new("sh");
			cmd.env("FILE", &path)
				.arg("-ec")
				.arg(
					r#"
				test "$1 $2 $3 $4" = "--format json network nearby"
				test "$6 $7" = "--bind 10.0.0.1"
				if [ "$5" = send ]; then
					test "$8 $9" = "-- invitation"
					test "${10}" = "$FILE"
				else
					test "$5 $8" = "receive --output"
					test "$9" = "$FILE"
				fi
				echo '["progress","1","2"]'
				read -r answer
				test "$answer" = decline
				echo '["declined"]'
			"#,
				)
				.arg("wing");
			let (tx, mut rx) = mpsc::unbounded_channel();
			let events = Channel::new(move |body| {
				let InvokeResponseBody::Json(json) = body else {
					panic!("expected JSON")
				};
				tx.send(serde_json::from_str::<Vec<String>>(&json).unwrap())
					.unwrap();
				Ok(())
			});
			let (control, controls) = mpsc::channel(1);
			control.try_send("decline".into()).unwrap();
			tokio::time::timeout(
				std::time::Duration::from_secs(10),
				run_cli(cmd, bind, invite, path.clone(), events, controls),
			)
			.await
			.unwrap()
			.unwrap();
			assert_eq!(rx.try_recv().unwrap(), ["progress", "1", "2"]);
			assert_eq!(rx.try_recv().unwrap(), ["declined"]);
		}
		for script in ["echo invalid", "exit 1"] {
			let mut cmd = Command::new("sh");
			cmd.args(["-c", script]);
			assert_eq!(
				run_cli(
					cmd,
					bind,
					None,
					path.clone(),
					Channel::new(|_| Ok(())),
					mpsc::channel(1).1
				)
				.await
				.unwrap_err(),
				"protocol"
			);
		}
	}

	#[tokio::test]
	async fn nearby_commands_reject_foreign_windows_before_touching_the_session() {
		use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

		let app = tauri::test::mock_app();
		let window = |label: &str| {
			WebviewWindowBuilder::new(&app, label, WebviewUrl::default())
				.build()
				.unwrap()
		};
		let main = window("main");
		let wingdrop = window("wingdrop");
		let (tx, mut rx) = mpsc::channel(2);
		app.manage(Nearby(Mutex::new(Some(tx))));
		let bind = Ipv4Addr::new(192, 168, 1, 2);
		let start = |window, ip, invite| {
			nearby_start(
				window,
				app.state(),
				ip,
				invite,
				String::new(),
				Channel::new(|_| Ok(())),
			)
		};

		assert_eq!(nearby_networks(main.clone()).await.unwrap_err(), "window");
		assert_eq!(
			nearby_answer(main.clone(), app.state(), "cancel".into()).unwrap_err(),
			"window"
		);
		assert_eq!(start(main, bind, None).await.unwrap_err(), "window");
		assert_eq!(
			start(wingdrop.clone(), Ipv4Addr::LOCALHOST, None)
				.await
				.unwrap_err(),
			"network"
		);
		for invite in ["-option".to_owned(), "x".repeat(97)] {
			assert_eq!(
				start(wingdrop.clone(), bind, Some(invite))
					.await
					.unwrap_err(),
				"invite"
			);
		}
		assert_eq!(
			start(wingdrop.clone(), bind, None).await.unwrap_err(),
			"busy"
		);
		assert_eq!(
			nearby_answer(wingdrop.clone(), app.state(), "invalid".into()).unwrap_err(),
			"code"
		);
		assert!(matches!(
			rx.try_recv(),
			Err(mpsc::error::TryRecvError::Empty)
		));
		nearby_answer(wingdrop.clone(), app.state(), "decline".into()).unwrap();
		assert_eq!(rx.try_recv().unwrap(), "decline");
		app.state::<Nearby>().close();
		assert_eq!(
			nearby_answer(wingdrop, app.state(), "cancel".into()).unwrap_err(),
			"closed"
		);
	}

	#[tokio::test]
	async fn picker_outcomes_release_the_session_and_notify_the_window() {
		use tauri::ipc::InvokeResponseBody;
		use tauri_plugin_dialog::FilePath;
		let state = Nearby::default();
		let bind = Ipv4Addr::new(10, 0, 0, 1);
		let (tx, mut rx) = mpsc::unbounded_channel();
		let events = Channel::new(move |body| {
			let InvokeResponseBody::Json(json) = body else {
				panic!("expected JSON")
			};
			tx.send(serde_json::from_str::<Vec<String>>(&json).unwrap())
				.unwrap();
			Ok(())
		});
		start_session(&state, bind, None, events.clone(), || None)
			.await
			.unwrap();
		assert_eq!(rx.try_recv().unwrap(), ["cancelled"]);
		let error = start_session(&state, bind, Some("invite".into()), events.clone(), || {
			Some(FilePath::Path("relative".into()))
		})
		.await
		.unwrap_err();
		assert_eq!(error, "path");
		assert!(rx.try_recv().is_err());

		let closed = Channel::new(|_| Err(tauri::Error::AssetNotFound("window".into())));
		let path = std::env::temp_dir().join("transfer");
		let error = start_session(&state, bind, None, closed, move || {
			Some(FilePath::Path(path))
		})
		.await
		.unwrap_err();
		assert_eq!(error, "closed");
		assert!(state.0.lock().unwrap().is_none());
	}

	#[tokio::test]
	async fn wingdrop_lists_only_private_ipv4_addresses() {
		let app = tauri::test::mock_app();
		let window =
			tauri::WebviewWindowBuilder::new(&app, "wingdrop", tauri::WebviewUrl::default())
				.build()
				.unwrap();
		for (ip, _) in nearby_networks(window).await.unwrap() {
			assert!(ip.parse::<Ipv4Addr>().unwrap().is_private());
		}
	}

	#[test]
	fn only_wingdrop_controls_a_transfer() {
		assert!(check_window("wingdrop").is_ok());
		assert!(check_window("main").is_err());
		assert!(check_window("wingdrop-other").is_err());
	}

	#[test]
	fn closing_the_window_cancels_once_and_releases_the_session() {
		let (sender, mut receiver) = mpsc::channel(2);
		let state = Nearby(Mutex::new(Some(sender)));
		state.close();
		state.close();
		assert_eq!(receiver.try_recv().unwrap(), "cancel");
		assert!(receiver.is_closed());
		assert!(state.0.lock().unwrap().is_none());
	}
}
