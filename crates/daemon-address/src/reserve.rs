//! # Taking an address
//!
//! A daemon takes its address before it opens a library and listens on it afterwards.

use std::{io, net::SocketAddr};

use tokio::net::{TcpListener, TcpSocket};

/// An address that this process alone may listen on.
pub struct Reserved {
	socket: TcpSocket,
	_guard: guard::Guard,
}

impl Reserved {
	pub fn address(&self) -> io::Result<SocketAddr> {
		self.socket.local_addr()
	}

	/// Starts to accept clients. From here on the listening socket keeps others away.
	pub fn listen(self, backlog: u32) -> io::Result<TcpListener> {
		self.socket.listen(backlog)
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
		let taken = socket
			.bind(address)
			.and_then(|()| guard::take(socket.local_addr()?));
		match taken {
			Ok(guard) => {
				return Ok(Reserved {
					socket,
					_guard: guard,
				})
			}
			Err(error) => failure = error,
		}
	}
	Err(failure)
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

		let _listener = reserved.listen(1).unwrap();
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
}
