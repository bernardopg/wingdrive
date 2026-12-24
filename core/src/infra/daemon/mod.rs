//! Client-agnostic daemon infrastructure

pub mod bootstrap;
pub mod client;
pub mod event_buffer;
pub mod health;
pub mod rpc;
pub mod types;

/// Names the loopback port of the daemon that runs without an instance name. A
/// server that shares the network with a desktop daemon needs its own port.
pub const PORT_VARIABLE: &str = "WING_DAEMON_PORT";

const DEFAULT_PORT: u16 = 6969;

/// Where the daemon that runs without an instance name listens, for the daemon
/// and its clients.
pub fn default_address() -> Result<String, String> {
	address_with(std::env::var(PORT_VARIABLE).ok().as_deref())
}

fn address_with(port: Option<&str>) -> Result<String, String> {
	let port = match port.map(str::trim).filter(|port| !port.is_empty()) {
		None => DEFAULT_PORT,
		Some(port) => port
			.parse()
			.ok()
			.filter(|port| *port != 0)
			.ok_or_else(|| format!("{PORT_VARIABLE} is not a port: {port:?}"))?,
	};
	Ok(format!("127.0.0.1:{port}"))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_port_comes_from_the_environment() {
		assert_eq!(address_with(None).unwrap(), "127.0.0.1:6969");
		assert_eq!(address_with(Some("")).unwrap(), "127.0.0.1:6969");
		assert_eq!(address_with(Some("6979")).unwrap(), "127.0.0.1:6979");
		for wrong in ["0", "70000", "port"] {
			let error = address_with(Some(wrong)).unwrap_err();
			assert!(error.contains(PORT_VARIABLE), "{error}");
		}
	}
}
