//! # One-shot nearby Wingdrop
//! Each command owns a fresh, LAN-bound endpoint with a single ALPN. Neither side loads a library.

use std::{
	io::Write,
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

pub async fn run(cmd: Nearby) -> Result<()> {
	let ip = match &cmd {
		Nearby::Receive { bind, .. } | Nearby::Send { bind, .. } => *bind,
	};
	let ep = endpoint(ip).await?;
	let result = match cmd {
		Nearby::Receive { output, ttl, .. } => receive(&ep, output, ttl).await,
		Nearby::Send { invite, file, .. } => send(&ep, &invite, file).await,
	};
	// Flush QUIC close frames on expiry too, so the sender can retry immediately.
	ep.close().await;
	result
}

async fn send(ep: &Endpoint, invite: &str, path: PathBuf) -> Result<()> {
	let addr = parse_invite(invite)?;
	let mut file = tokio::fs::File::open(&path).await?;
	let meta = file.metadata().await?;
	ensure!(meta.is_file(), "Offer a regular file");
	let name = path
		.file_name()
		.context("Missing filename")?
		.to_string_lossy();
	ensure!(name.len() <= 1024, "Filename too long");
	println!("Sender code: {}", &ep.id().to_string()[..16]);
	std::io::stdout().flush()?;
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
		while left > 0 {
			let len = left.min(buf.len() as u64) as usize;
			file.read_exact(&mut buf[..len]).await?;
			hash.update(&buf[..len]);
			tx.write_all(&buf[..len]).await?;
			left -= len as u64;
		}
		tx.write_all(hash.finalize().as_bytes()).await?;
		tx.finish()?;
		rx.read_exact(&mut reply).await?;
		ensure!(reply == [2], "Receiver did not confirm the file");
		Ok::<_, anyhow::Error>(())
	})
	.await??;
	println!("File received and verified.");
	Ok(())
}

async fn confirm(id: EndpointId) -> Result<bool> {
	// A blocking stdin task in Tokio would keep the runtime alive after expiry.
	let (tx, rx) = tokio::sync::oneshot::channel();
	std::thread::spawn(move || {
		let mut answer = String::new();
		let _ = tx.send(std::io::stdin().read_line(&mut answer).map(|_| answer));
	});
	Ok(rx.await??.trim() == &id.to_string()[..16])
}

async fn receive(ep: &Endpoint, output: PathBuf, ttl: u64) -> Result<()> {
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
	println!("Invitation: {}@{}", ep.id(), addr);
	std::io::stdout().flush()?;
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
		println!(
			"Offered {name:?} ({size} bytes). Enter the sender’s 16-character code or decline:"
		);
		std::io::stdout().flush()?;
		if !confirm(conn.remote_id()).await? {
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
		while left > 0 {
			let len = left.min(buf.len() as u64) as usize;
			rx.read_exact(&mut buf[..len]).await?;
			hash.update(&buf[..len]);
			file.write_all(&buf[..len]).await?;
			left -= len as u64;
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
	println!("File verified and saved.");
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
