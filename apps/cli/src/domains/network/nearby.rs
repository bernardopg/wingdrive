//! # One-shot nearby Wingdrop
//! Each command owns a fresh, LAN-bound endpoint with a single ALPN. Neither side loads a library.

use std::{
	net::{Ipv4Addr, SocketAddrV4},
	path::PathBuf,
	time::Duration,
};

use anyhow::{ensure, Context, Result};
use clap::Subcommand;
use iroh::{
	endpoint::{presets, IncomingAddr},
	Endpoint, EndpointAddr, EndpointId, RelayMode,
};
use tokio::{
	io::{AsyncReadExt, AsyncWriteExt},
	time::{timeout, timeout_at, Instant},
};

const ALPN: &[u8] = b"wingdrive/nearby/1";
const TRANSFER_LIMIT: Duration = Duration::from_secs(3600);

#[derive(Debug, Subcommand)]
pub enum Nearby {
	/// Create a single-use invite. Type the sender's code to accept, or decline
	Receive {
		#[arg(long)]
		bind: Ipv4Addr,
		/// New file in an existing directory
		#[arg(long)]
		output: PathBuf,
		/// Seconds to connect and approve
		#[arg(long, default_value_t=90, value_parser=clap::value_parser!(u64).range(1..=300))]
		ttl: u64,
	},
	/// Offer one file to a nearby receiver using their invitation
	Send {
		#[arg(long)]
		bind: Ipv4Addr,
		invite: String,
		file: PathBuf,
	},
}

fn parse_invite(s: &str) -> Result<EndpointAddr> {
	let (key, addr) = s
		.split_once('@')
		.context("Expected receiver-id@address:port")?;
	let addr = addr.parse::<SocketAddrV4>()?;
	ensure!(
		addr.ip().is_private() && addr.port() != 0,
		"Expected a private LAN address"
	);
	Ok(EndpointAddr::new(key.parse::<EndpointId>()?).with_ip_addr(addr.into()))
}

async fn endpoint(ip: Ipv4Addr) -> Result<Endpoint> {
	ensure!(ip.is_private(), "Bind to a private LAN IPv4 address");
	Ok(Endpoint::builder(presets::Minimal)
		.clear_ip_transports()
		.bind_addr((ip, 0))?
		.relay_mode(RelayMode::Disabled)
		.alpns(vec![ALPN.to_vec()])
		.bind()
		.await?)
}

// The desktop consumes one JSON array per line. Keep file names out of the control channel.
fn event(fields: &[&str]) -> Result<()> {
	let line = serde_json::to_string(fields)?;
	// An error instead of an exit: a transfer removes its unfinished file first.
	crate::stdio::write(format_args!("{line}\n"))?;
	Ok(())
}

struct Session {
	desktop: bool,
	answer: tokio::sync::oneshot::Receiver<String>,
}

impl Session {
	fn new(desktop: bool) -> (Self, tokio::sync::oneshot::Receiver<()>) {
		let (answer_tx, answer) = tokio::sync::oneshot::channel();
		let (cancel_tx, cancel) = tokio::sync::oneshot::channel();
		// A blocking stdin task in Tokio would keep the runtime alive after expiry.
		if desktop {
			std::thread::spawn(move || {
				let mut answer = Some(answer_tx);
				let mut line = String::new();
				while std::io::stdin().read_line(&mut line).is_ok_and(|n| n > 0) {
					if line.trim() == "cancel" {
						break;
					}
					if let Some(tx) = answer.take() {
						let _ = tx.send(std::mem::take(&mut line));
					} else {
						break;
					}
				}
				let _ = cancel_tx.send(());
			});
		}
		(Self { desktop, answer }, cancel)
	}

	async fn confirm(&mut self, id: EndpointId) -> Result<bool> {
		let value = if self.desktop {
			(&mut self.answer).await?
		} else {
			let (tx, rx) = tokio::sync::oneshot::channel();
			std::thread::spawn(move || {
				let mut answer = String::new();
				let _ = tx.send(std::io::stdin().read_line(&mut answer).map(|_| answer));
			});
			rx.await??
		};
		Ok(value.trim() == &id.to_string()[..16])
	}

	fn progress(&self, left: u64, total: u64) -> Result<()> {
		if self.desktop {
			event(&["progress", &(total - left).to_string(), &total.to_string()])?;
		}
		Ok(())
	}
}

pub async fn run(cmd: Nearby, desktop: bool) -> Result<()> {
	let ip = match &cmd {
		Nearby::Receive { bind, .. } | Nearby::Send { bind, .. } => *bind,
	};
	let ep = endpoint(ip).await?;
	let (mut session, cancel) = Session::new(desktop);
	let transfer = async {
		match cmd {
			Nearby::Receive { output, ttl, .. } => receive(&ep, output, ttl, &mut session).await,
			Nearby::Send { invite, file, .. } => send(&ep, &invite, file, &session).await,
		}
	};
	let result = tokio::select! {
		_ = cancel, if desktop => Err(anyhow::anyhow!("Cancelled")),
		result = transfer => result,
	};
	// Flush QUIC close frames on expiry too, so the sender can retry immediately.
	ep.close().await;
	if desktop {
		let status = match &result {
			Ok(()) => "done",
			Err(e) => match e.to_string().as_str() {
				"Invitation expired" | "Invitation expired or unreachable" => "expired",
				"Destination already exists" => "exists",
				"Offer declined" => "declined",
				"Cancelled" => "cancelled",
				_ => "failed",
			},
		};
		event(&[status])?;
	}
	result
}

async fn send(ep: &Endpoint, invite: &str, path: PathBuf, session: &Session) -> Result<()> {
	let addr = parse_invite(invite)?;
	let mut file = tokio::fs::File::open(&path).await?;
	let meta = file.metadata().await?;
	ensure!(meta.is_file(), "Offer a regular file");
	let name = path
		.file_name()
		.context("Missing filename")?
		.to_string_lossy();
	ensure!(name.len() <= 1024, "Filename too long");
	let key = ep.id().to_string();
	if session.desktop {
		event(&["code", &key[..16]])?;
	} else {
		println!("Sender code: {}", &key[..16]);
	}
	crate::stdio::flush();
	let conn = timeout(Duration::from_secs(10), ep.connect(addr, ALPN))
		.await
		.context("Invitation expired or unreachable")??;
	let (mut tx, mut rx) = conn.open_bi().await?;
	tx.write_all(&meta.len().to_be_bytes()).await?;
	tx.write_all(&(name.len() as u16).to_be_bytes()).await?;
	tx.write_all(name.as_bytes()).await?;
	let mut reply = [0];
	timeout(Duration::from_secs(305), rx.read_exact(&mut reply)).await??;
	ensure!(reply == [1], "Offer declined");
	timeout(TRANSFER_LIMIT, async {
		let mut hash = blake3::Hasher::new();
		let mut buf = vec![0; 65536];
		let mut left = meta.len();
		session.progress(left, left)?;
		while left > 0 {
			let len = left.min(buf.len() as u64) as usize;
			file.read_exact(&mut buf[..len]).await?;
			hash.update(&buf[..len]);
			tx.write_all(&buf[..len]).await?;
			left -= len as u64;
			if left == 0 || (meta.len() - left) % (1024 * 1024) == 0 {
				session.progress(left, meta.len())?;
			}
		}
		tx.write_all(hash.finalize().as_bytes()).await?;
		tx.finish()?;
		rx.read_exact(&mut reply).await?;
		ensure!(reply == [2], "Receiver did not confirm the file");
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	if !session.desktop {
		println!("File received and verified.");
	}
	Ok(())
}

async fn receive(ep: &Endpoint, output: PathBuf, ttl: u64, session: &mut Session) -> Result<()> {
	ensure!(
		!tokio::fs::try_exists(&output).await?,
		"Destination already exists"
	);
	let addr = ep
		.bound_sockets()
		.into_iter()
		.next()
		.context("Missing LAN socket")?;
	let deadline = Instant::now() + Duration::from_secs(ttl);
	if session.desktop {
		event(&["invite", &format!("{}@{}", ep.id(), addr), &ttl.to_string()])?;
	} else {
		println!("Invitation: {}@{}", ep.id(), addr);
	}
	crate::stdio::flush();
	let (conn, mut tx, mut rx, size) = timeout_at(deadline, async {
		let incoming = ep.accept().await.context("Endpoint closed")?;
		let IncomingAddr::Ip(std::net::SocketAddr::V4(addr)) = incoming.remote_addr() else {
			anyhow::bail!("Expected an IPv4 sender");
		};
		ensure!(addr.ip().is_private(), "Expected a LAN sender");
		let conn = incoming.await?;
		let (mut tx, mut rx) = conn.accept_bi().await?;
		let mut size = [0; 8];
		rx.read_exact(&mut size).await?;
		let size = u64::from_be_bytes(size);
		let mut len = [0; 2];
		rx.read_exact(&mut len).await?;
		let len = u16::from_be_bytes(len) as usize;
		ensure!((1..=1024).contains(&len), "Invalid filename length");
		let mut name = vec![0; len];
		rx.read_exact(&mut name).await?;
		let name = std::str::from_utf8(&name)?;
		if session.desktop {
			event(&["offer", name, &size.to_string()])?;
		} else {
			println!(
				"Offered {name:?} ({size} bytes). Enter the sender’s 16-character code or decline:"
			);
			crate::stdio::flush();
		}
		if !session.confirm(conn.remote_id()).await? {
			tx.write_all(&[0]).await?;
			tx.finish()?;
			let _ = tx.stopped().await;
			anyhow::bail!("Offer declined");
		}
		Ok::<_, anyhow::Error>((conn, tx, rx, size))
	})
	.await
	.context("Invitation expired")??;
	timeout(TRANSFER_LIMIT, async {
		let parent = output
			.parent()
			.filter(|p| !p.as_os_str().is_empty())
			.unwrap_or(std::path::Path::new("."))
			.to_owned();
		let tmp =
			tokio::task::spawn_blocking(move || tempfile::NamedTempFile::new_in(parent)).await??;
		let (file, path) = tmp.into_parts();
		let mut file = tokio::fs::File::from_std(file);
		tx.write_all(&[1]).await?;
		let mut hash = blake3::Hasher::new();
		let mut buf = vec![0; 65536];
		let mut left = size;
		session.progress(left, left)?;
		while left > 0 {
			let len = left.min(buf.len() as u64) as usize;
			rx.read_exact(&mut buf[..len]).await?;
			hash.update(&buf[..len]);
			file.write_all(&buf[..len]).await?;
			left -= len as u64;
			if left == 0 || (size - left) % (1024 * 1024) == 0 {
				session.progress(left, size)?;
			}
		}
		let digest = rx.read_to_end(32).await?;
		ensure!(digest == hash.finalize().as_bytes(), "File digest mismatch");
		file.flush().await?;
		file.sync_all().await?;
		drop(file);
		tokio::task::spawn_blocking(move || path.persist_noclobber(output)).await??;
		tx.write_all(&[2]).await?;
		tx.finish()?;
		let _ = tx.stopped().await;
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	drop(conn);
	if !session.desktop {
		println!("File verified and saved.");
	}
	Ok(())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn invitations_require_a_private_literal_and_valid_key() {
		let id = iroh::SecretKey::generate().public();
		assert!(parse_invite(&format!("{id}@192.168.2.3:1234")).is_ok());
		for addr in [
			"localhost:8080",
			"127.0.0.1:80",
			"100.64.0.1:80",
			"192.168.2.3:0",
			"8.8.8.8:53",
		] {
			assert!(parse_invite(&format!("{id}@{addr}")).is_err());
		}
		assert!(parse_invite("invalid@192.168.2.3:1234").is_err());
	}
}
