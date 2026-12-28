//! # Taking an address
//!
//! A daemon takes its address before it opens a library and listens on it afterwards.

use std::{io, net::SocketAddr, time::Instant};

use tokio::net::{TcpListener, TcpSocket};

use crate::{PATIENCE, RETRY_INTERVAL};

/// An address that this process alone may listen on.
pub struct Reserved {
	socket: TcpSocket,
	guard: Guard,
}

/// Keeps other daemons away from the address until it is dropped.
pub struct Guard(#[allow(dead_code)] guard::Guard);

impl Reserved {
	pub fn address(&self) -> io::Result<SocketAddr> {
		self.socket.local_addr()
	}

	/// Starts to accept clients. The guard has to live as long as the listener: a second daemon
	/// can have bound the address an instant before, and would find the guard free.
	pub fn listen(self, backlog: u32) -> io::Result<(TcpListener, Guard)> {
		Ok((self.socket.listen(backlog)?, self.guard))
	}
}

/// Takes `address` without accepting connections on it.
///
/// Clients read an accepted connection as "the daemon is ready", and the kernel
/// accepts for any listener, even one dropped an instant later. So the address
/// is only bound while the core opens, and the socket listens after that. Bind
/// still fails when another daemon listens there, and the guard finds one that has
/// only bound it so far.
pub async fn reserve(address: &str) -> io::Result<Reserved> {
	let mut failure = io::Error::new(
		io::ErrorKind::InvalidInput,
		"the name resolves to no address",
	);
	for address in tokio::net::lookup_host(address).await? {
		let socket = if address.is_ipv4() {
			TcpSocket::new_v4()?
		} else {
			TcpSocket::new_v6()?
		};
		// Closed connections of a previous daemon would hold the port for a minute.
		// On Windows the option lets two sockets share a port instead.
		#[cfg(unix)]
		socket.set_reuseaddr(true)?;
		let taken = match socket.bind(address) {
			Ok(()) => take_guard(socket.local_addr()?).await,
			Err(error) => Err(error),
		};
		match taken {
			Ok(guard) => return Ok(Reserved { socket, guard }),
			Err(error) => failure = error,
		}
	}
	Err(failure)
}

async fn take_guard(address: SocketAddr) -> io::Result<Guard> {
	let deadline = Instant::now() + PATIENCE;
	loop {
		match guard::take(address) {
			Err(error) if error.kind() == io::ErrorKind::AddrInUse && Instant::now() < deadline => {
				tokio::time::sleep(RETRY_INTERVAL).await;
			}
			taken => return taken.map(Guard),
		}
	}
}

/// Linux lets two sockets with `SO_REUSEADDR` bind one address as long as neither listens, so
/// two daemons that start together would both get it. The second one would fail only when it
/// listens, with its libraries already open.
///
/// An abstract socket name has one owner. It belongs to the network namespace, as a loopback
/// port does, so it also counts between a container on the host network and its host, and the
/// kernel frees it with the process.
#[cfg(target_os = "linux")]
mod guard {
	use std::{
		io,
		net::SocketAddr,
		os::{
			linux::net::SocketAddrExt,
			unix::net::{SocketAddr as UnixAddress, UnixListener},
		},
	};

	pub(super) type Guard = Option<UnixListener>;

	pub(super) fn take(address: SocketAddr) -> io::Result<Guard> {
		let name = UnixAddress::from_abstract_name(format!("wingdrive-daemon:{address}"))?;
		match UnixListener::bind_addr(&name) {
			Ok(listener) => Ok(Some(listener)),
			Err(error) if error.kind() == io::ErrorKind::AddrInUse => Err(error),
			Err(error) => {
				tracing::warn!("Cannot tell whether another daemon starts on {address}: {error}");
				Ok(None)
			}
		}
	}
}

/// Elsewhere the second bind fails by itself.
#[cfg(not(target_os = "linux"))]
mod guard {
	use std::{io, net::SocketAddr};

	pub(super) type Guard = ();

	pub(super) fn take(_address: SocketAddr) -> io::Result<Guard> {
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use tokio::net::TcpStream;

	#[tokio::test]
	async fn a_reserved_address_refuses_clients_until_it_listens() {
		let reserved = reserve("127.0.0.1:0").await.unwrap();
		let address = reserved.address().unwrap().to_string();
		let refused = TcpStream::connect(&address).await.unwrap_err();
		assert_eq!(refused.kind(), io::ErrorKind::ConnectionRefused);

		let _listening = reserved.listen(1).unwrap();
		TcpStream::connect(&address).await.unwrap();
		let taken = reserve(&address).await.err().unwrap();
		assert_eq!(taken.kind(), io::ErrorKind::AddrInUse);
	}

	#[tokio::test]
	async fn an_address_that_does_not_listen_yet_is_taken_too() {
		let first = reserve("127.0.0.1:0").await.unwrap();
		let address = first.address().unwrap().to_string();
		let taken = reserve(&address).await.err().unwrap();
		assert_eq!(taken.kind(), io::ErrorKind::AddrInUse);

		drop(first);
		reserve(&address).await.unwrap();
	}

	/// Between `fork` and `exec` a child has every socket of its parent. A daemon that starts
	/// right after another one ended must not fail over that.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn an_address_that_a_child_still_holds_is_waited_for() {
		let first = reserve("127.0.0.1:0").await.unwrap();
		let address = first.address().unwrap().to_string();
		let of_child = first.guard.0.as_ref().unwrap().try_clone().unwrap();
		drop(first);
		tokio::spawn(async move {
			tokio::time::sleep(PATIENCE / 5).await;
			drop(of_child);
		});
		reserve(&address).await.unwrap();
	}

	/// The second daemon binds the address before the first one listens, and asks for the guard
	/// after that.
	#[cfg(target_os = "linux")]
	#[tokio::test]
	async fn the_guard_stays_taken_while_its_owner_listens() {
		let first = reserve("127.0.0.1:0").await.unwrap();
		let address = first.address().unwrap();
		let second = TcpSocket::new_v4().unwrap();
		second.set_reuseaddr(true).unwrap();
		second.bind(address).unwrap();
		let listening = first.listen(1).unwrap();
		assert!(guard::take(address).is_err());
		drop(listening);
		assert!(guard::take(address).is_ok());
	}
}
