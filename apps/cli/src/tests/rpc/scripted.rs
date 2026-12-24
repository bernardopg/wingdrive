//! A scripted daemon that answers by method name, in any order, plus helpers that run a command
//! in a child process of this test binary so its printed output can be checked.
//!
//! The plain `fixture` in `rpc.rs` serves one request per step, in order. Commands that stream
//! (job, event and log monitors) open their subscription concurrently with their queries, so the
//! order is not fixed; the scripted daemon below handles every connection on its own task and
//! picks the reply by method.

use super::*;
use std::{
	collections::{HashMap, VecDeque},
	path::{Path, PathBuf},
	sync::{Arc, Mutex},
};
use tokio::io::AsyncReadExt;

/// The test this binary runs as a child to execute one CLI command.
const CHILD: &str = "tests::rpc::scripted::scripted_command_child";

/// One request the scripted daemon received.
#[derive(Debug, Clone)]
pub(crate) struct Seen {
	pub method: String,
	pub library: Option<uuid::Uuid>,
	pub payload: Value,
}

/// Replies by method, plus the lines a subscription receives.
#[derive(Default)]
pub(crate) struct Script {
	replies: HashMap<String, VecDeque<String>>,
	events: Vec<String>,
	logs: Vec<String>,
}

impl Script {
	/// A script whose daemon lists one library, `LIBRARY`.
	pub fn with_library() -> Self {
		Self::default().ok(
			"query:libraries.list",
			json!([{ "id": LIBRARY, "name": "isolated", "path": "fixture", "stats": null }]),
		)
	}

	/// Answer `method` with `value`. Several replies for one method are used in order; the last
	/// one answers every later request.
	pub fn ok(self, method: &str, value: Value) -> Self {
		self.reply(method, DaemonResponse::JsonOk(value))
	}

	/// Answer `method` with a daemon error.
	pub fn fail(self, method: &str, error: DaemonError) -> Self {
		self.reply(method, DaemonResponse::Error(error))
	}

	fn reply(mut self, method: &str, response: DaemonResponse) -> Self {
		self.replies
			.entry(method.to_owned())
			.or_default()
			.push_back(serde_json::to_string(&response).unwrap());
		self
	}

	/// An event every event subscription receives, in order, before the stream ends.
	pub fn event(mut self, event: wing_core::infra::event::Event) -> Self {
		self.events
			.push(serde_json::to_string(&DaemonResponse::Event(event)).unwrap());
		self
	}

	/// A raw line every event subscription receives.
	pub fn event_line(mut self, line: &str) -> Self {
		self.events.push(line.to_owned());
		self
	}

	/// A log message every log subscription receives, in order, before the stream ends.
	pub fn log(mut self, message: wing_core::infra::event::log_emitter::LogMessage) -> Self {
		self.logs
			.push(serde_json::to_string(&DaemonResponse::LogMessage(message)).unwrap());
		self
	}

	pub async fn start(self) -> Daemon {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let addr = listener.local_addr().unwrap().to_string();
		let seen = Arc::new(Mutex::new(Vec::new()));
		let script = Arc::new(Mutex::new(self));
		let task = {
			let seen = seen.clone();
			tokio::spawn(async move {
				while let Ok((stream, _)) = listener.accept().await {
					tokio::spawn(serve(stream, script.clone(), seen.clone()));
				}
			})
		};
		Daemon { addr, seen, task }
	}
}

/// A running scripted daemon; it stops when dropped.
pub(crate) struct Daemon {
	pub addr: String,
	seen: Arc<Mutex<Vec<Seen>>>,
	task: tokio::task::JoinHandle<()>,
}

impl Drop for Daemon {
	fn drop(&mut self) {
		self.task.abort();
	}
}

impl Daemon {
	/// Every request received so far, in arrival order.
	pub fn seen(&self) -> Vec<Seen> {
		self.seen.lock().unwrap().clone()
	}

	/// The payloads sent with `method`.
	pub fn payloads(&self, method: &str) -> Vec<Value> {
		self.seen()
			.into_iter()
			.filter(|seen| seen.method == method)
			.map(|seen| seen.payload)
			.collect()
	}

	/// The single payload sent with `method`.
	pub fn payload(&self, method: &str) -> Value {
		let payloads = self.payloads(method);
		assert_eq!(payloads.len(), 1, "{method}: {:?}", self.seen());
		payloads.into_iter().next().unwrap()
	}

	/// Whether any request used `method`.
	pub fn called(&self, method: &str) -> bool {
		self.seen().iter().any(|seen| seen.method == method)
	}
}

async fn serve(
	mut stream: tokio::net::TcpStream,
	script: Arc<Mutex<Script>>,
	seen: Arc<Mutex<Vec<Seen>>>,
) {
	// A query or action ends with EOF; a subscription ends with a newline and stays open.
	let mut bytes = Vec::new();
	let mut chunk = [0u8; 4096];
	loop {
		match stream.read(&mut chunk).await {
			Ok(0) | Err(_) => break,
			Ok(n) => {
				bytes.extend_from_slice(&chunk[..n]);
				if bytes.contains(&b'\n') {
					break;
				}
			}
		}
	}
	let Ok(request) = serde_json::from_slice::<DaemonRequest>(bytes.trim_ascii()) else {
		return;
	};
	let (record, lines, streaming) = match request {
		DaemonRequest::Query {
			method,
			library_id,
			payload,
		}
		| DaemonRequest::Action {
			method,
			library_id,
			payload,
		} => {
			let reply = {
				let mut script = script.lock().unwrap();
				match script.replies.get_mut(&method) {
					Some(queue) if queue.len() > 1 => queue.pop_front(),
					Some(queue) => queue.front().cloned(),
					None => None,
				}
			}
			.unwrap_or_else(|| {
				serde_json::to_string(&DaemonResponse::Error(DaemonError::HandlerNotFound(
					format!("unscripted {method}"),
				)))
				.unwrap()
			});
			(
				Seen {
					method,
					library: library_id,
					payload,
				},
				vec![reply],
				false,
			)
		}
		DaemonRequest::Subscribe {
			event_types,
			filter,
		} => {
			let mut lines = vec![serde_json::to_string(&DaemonResponse::Subscribed).unwrap()];
			lines.extend(script.lock().unwrap().events.iter().cloned());
			(
				Seen {
					method: "subscribe".into(),
					library: None,
					payload: json!({ "event_types": event_types, "filter": filter }),
				},
				lines,
				true,
			)
		}
		DaemonRequest::SubscribeLogs { filter } => {
			let mut lines = vec![serde_json::to_string(&DaemonResponse::LogsSubscribed).unwrap()];
			lines.extend(script.lock().unwrap().logs.iter().cloned());
			(
				Seen {
					method: "subscribe_logs".into(),
					library: None,
					payload: json!({ "filter": filter }),
				},
				lines,
				true,
			)
		}
		other => (
			Seen {
				method: format!("{other:?}"),
				library: None,
				payload: Value::Null,
			},
			vec![serde_json::to_string(&DaemonResponse::Pong).unwrap()],
			false,
		),
	};
	seen.lock().unwrap().push(record);
	for line in lines {
		if stream.write_all(line.as_bytes()).await.is_err() {
			return;
		}
		if streaming && stream.write_all(b"\n").await.is_err() {
			return;
		}
	}
	let _ = stream.shutdown().await;
}

/// Runs `args` in this process against `daemon` with a fresh data directory.
pub(crate) async fn run_in_process(
	daemon: &Daemon,
	args: &[&str],
	format: OutputFormat,
) -> anyhow::Result<()> {
	let root = tempfile::tempdir().unwrap();
	run_in_dir(daemon, args, format, root.path()).await
}

/// Runs `args` in this process against `daemon` with `dir` as the data directory.
pub(crate) async fn run_in_dir(
	daemon: &Daemon,
	args: &[&str],
	format: OutputFormat,
	dir: &Path,
) -> anyhow::Result<()> {
	let cli = Cli::try_parse_from(args).unwrap();
	tokio::time::timeout(
		Duration::from_secs(10),
		run_client_command(
			cli.command,
			format,
			dir.to_path_buf(),
			None,
			daemon.addr.clone(),
		),
	)
	.await
	.expect("CLI command timed out")
}

/// What a command printed when it ran in a child process.
#[derive(Debug)]
pub(crate) struct Captured {
	pub stdout: String,
	pub stderr: String,
	/// `None` when the command succeeded, else its error chain.
	pub error: Option<String>,
	/// The exit code of the command.
	pub code: u8,
}

impl Captured {
	pub fn ok(&self) -> &Self {
		assert!(self.error.is_none(), "{self:#?}");
		self
	}

	pub fn has(&self, text: &str) -> &Self {
		assert!(
			self.stdout.contains(text),
			"missing {text:?} in output:\n{}\n{}",
			self.stdout,
			self.stderr
		);
		self
	}

	pub fn lacks(&self, text: &str) -> &Self {
		assert!(
			!self.stdout.contains(text),
			"unexpected {text:?} in output:\n{}",
			self.stdout
		);
		self
	}

	/// The one JSON document on stdout. Anything else there breaks a script.
	pub fn json(&self) -> Value {
		// The test harness prints its own line before the command starts.
		let start = self
			.stdout
			.find(['{', '['])
			.unwrap_or_else(|| panic!("no JSON on stdout:\n{}\n{}", self.stdout, self.stderr));
		let (_, from) = self.stdout.split_at(start);
		let (document, _) = from.split_once("CHILD-RESULT: ").unwrap();
		serde_json::from_str(document).unwrap_or_else(|error| panic!("{error}:\n{document}"))
	}

	pub fn failed_with(&self, text: &str) -> &Self {
		let error = self
			.error
			.as_deref()
			.unwrap_or_else(|| panic!("command succeeded, expected {text:?}:\n{}", self.stdout));
		assert!(error.contains(text), "{error}");
		self
	}
}

/// Runs `args` in a child process of this test binary against `daemon` and returns its output.
/// `stdin` is what the command reads from standard input (closed when `None`).
pub(crate) async fn capture(
	daemon: &Daemon,
	args: &[&str],
	format: OutputFormat,
	stdin: Option<&str>,
) -> Captured {
	let root = tempfile::tempdir().unwrap();
	capture_in(daemon, args, format, stdin, root.path()).await
}

/// As `capture`, with `dir` as the data directory.
pub(crate) async fn capture_in(
	daemon: &Daemon,
	args: &[&str],
	format: OutputFormat,
	stdin: Option<&str>,
	dir: &Path,
) -> Captured {
	use std::process::Stdio;

	let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
	command
		.args(["--exact", CHILD, "--nocapture", "--test-threads", "1"])
		.env(
			"WING_TEST_SCRIPT_ARGS",
			serde_json::to_string(args).unwrap(),
		)
		.env("WING_TEST_SCRIPT_ADDR", &daemon.addr)
		.env("WING_TEST_SCRIPT_DIR", dir)
		.env(
			"WING_TEST_SCRIPT_FORMAT",
			match format {
				OutputFormat::Human => "human",
				OutputFormat::Json => "json",
			},
		)
		.env_remove("WING_CLI_YES")
		.stdin(if stdin.is_some() {
			Stdio::piped()
		} else {
			Stdio::null()
		})
		.stdout(Stdio::piped())
		.stderr(Stdio::piped())
		.kill_on_drop(true);
	let mut child = command.spawn().unwrap();
	if let Some(input) = stdin {
		let mut pipe = child.stdin.take().unwrap();
		pipe.write_all(input.as_bytes()).await.unwrap();
		drop(pipe);
	}
	let output = tokio::time::timeout(Duration::from_secs(20), child.wait_with_output())
		.await
		.expect("child command timed out")
		.unwrap();
	let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
	let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
	let (error, code) = ending(&stdout, &stderr);
	Captured {
		stdout,
		stderr,
		error,
		code,
	}
}

/// The error and the exit code that `scripted_command_child` printed. A terminal ends its lines
/// with a carriage return too.
fn ending(stdout: &str, stderr: &str) -> (Option<String>, u8) {
	let mut lines = stdout.lines().map(str::trim_end);
	let result = lines
		.find_map(|line| line.split_once("CHILD-RESULT: "))
		.map(|(_, result)| result)
		.unwrap_or_else(|| panic!("child did not finish:\n{stdout}\n{stderr}"));
	let error = (result != "ok").then(|| result.trim_start_matches("error: ").to_owned());
	let code = lines
		.find_map(|line| line.strip_prefix("CHILD-CODE: "))
		.map_or(0, |code| code.parse().unwrap());
	(error, code)
}

/// Runs the command a `capture` call describes and prints how it ended.
#[tokio::test]
async fn scripted_command_child() {
	let Some(args) = std::env::var_os("WING_TEST_SCRIPT_ARGS") else {
		return;
	};
	let args: Vec<String> = serde_json::from_str(args.to_str().unwrap()).unwrap();
	let addr = std::env::var("WING_TEST_SCRIPT_ADDR").unwrap();
	let dir = PathBuf::from(std::env::var_os("WING_TEST_SCRIPT_DIR").unwrap());
	let format = match std::env::var("WING_TEST_SCRIPT_FORMAT").as_deref() {
		Ok("json") => OutputFormat::Json,
		_ => OutputFormat::Human,
	};
	let cli = Cli::try_parse_from(args).unwrap();
	let result = run_client_command(cli.command, format, dir, None, addr).await;
	match result {
		Ok(()) => println!("CHILD-RESULT: ok"),
		Err(error) => println!(
			"CHILD-RESULT: error: {error:#}\nCHILD-CODE: {}",
			crate::util::exit::code_of(&error)
		),
	}
}

/// Runs `args` in a child process attached to a terminal, answering each prompt of `input` in
/// turn, and returns what the terminal showed and whether the command succeeded.
#[cfg(unix)]
pub(crate) async fn capture_tty(
	daemon: &Daemon,
	args: &[&str],
	input: &[(&str, &str)],
) -> Captured {
	use portable_pty::{native_pty_system, CommandBuilder, PtySize};
	use std::io::{Read, Write};

	let root = tempfile::tempdir().unwrap();
	let mut command = CommandBuilder::new(std::env::current_exe().unwrap());
	command.args(["--exact", CHILD, "--nocapture", "--test-threads", "1"]);
	command.env(
		"WING_TEST_SCRIPT_ARGS",
		serde_json::to_string(args).unwrap(),
	);
	command.env("WING_TEST_SCRIPT_ADDR", &daemon.addr);
	command.env("WING_TEST_SCRIPT_DIR", root.path());
	command.env_remove("WING_CLI_YES");

	let pty = native_pty_system()
		.openpty(PtySize {
			rows: 40,
			cols: 160,
			..PtySize::default()
		})
		.unwrap();
	let mut child = pty.slave.spawn_command(command).unwrap();
	drop(pty.slave);
	let mut reader = pty.master.try_clone_reader().unwrap();
	let mut writer = pty.master.take_writer().unwrap();
	let (send, mut receive) = tokio::sync::mpsc::unbounded_channel();
	let read_task = tokio::task::spawn_blocking(move || {
		let mut buffer = [0u8; 4096];
		while let Ok(length @ 1..) = reader.read(&mut buffer) {
			if send.send(buffer[..length].to_vec()).is_err() {
				break;
			}
		}
	});

	let mut output = Vec::new();
	let result = tokio::time::timeout(Duration::from_secs(15), async {
		let mut cursor = 0;
		for (prompt, response) in input {
			loop {
				if let Some(position) = output[cursor..]
					.windows(prompt.len())
					.position(|window| window == prompt.as_bytes())
				{
					cursor += position + prompt.len();
					break;
				}
				let Some(bytes) = receive.recv().await else {
					return Err(anyhow::anyhow!("child exited before prompt {prompt:?}"));
				};
				output.extend(bytes);
			}
			writer.write_all(response.as_bytes())?;
			writer.flush()?;
		}
		while let Some(bytes) = receive.recv().await {
			output.extend(bytes);
		}
		Ok::<_, anyhow::Error>(child.wait()?)
	})
	.await;
	if !matches!(result, Ok(Ok(_))) {
		let _ = child.kill();
		let _ = child.wait();
	}
	drop(writer);
	drop(pty.master);
	read_task.await.unwrap();
	let stdout = String::from_utf8_lossy(&output).into_owned();
	result
		.unwrap_or_else(|_| panic!("terminal command timed out:\n{stdout}"))
		.unwrap_or_else(|error| panic!("{error}:\n{stdout}"));
	let (error, code) = ending(&stdout, "");
	Captured {
		stdout,
		stderr: String::new(),
		error,
		code,
	}
}
