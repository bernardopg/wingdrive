//! # Which nodes are reachable
//!
//! Every protocol opens its own connection to a peer, and sync and remote
//! operations open one per request and drop it. A peer is reachable while at
//! least one of them is alive, so all of them are followed here, also those a
//! newer connection replaced in the map of active connections.
//!
//! ## How long until a lost peer counts as offline
//!
//! QUIC reports a connection that was closed at once, and one whose peer
//! vanished within [`SILENCE_LIMIT`]. After the last connection ends, the
//! device keeps its state for [`OFFLINE_GRACE`] while a new connection is
//! dialed. A peer that quits says goodbye and gets no grace.

use std::collections::HashMap;
use std::future::Future;
use std::sync::Mutex;
use std::time::Duration;

use iroh::endpoint::{ConnectError, Connection, ConnectionError, WeakConnectionHandle};
use iroh::{Endpoint, EndpointId, TransportAddr};

use crate::domain::device::ConnectionMethod;

/// How long a device stays connected after its last connection ended. A
/// replaced connection and a short network change take less than this.
pub const OFFLINE_GRACE: Duration = Duration::from_secs(10);

/// The longest iroh waits for a silent peer before it closes the connection:
/// 15 s on a direct path, 30 s through a relay.
pub const SILENCE_LIMIT: Duration = Duration::from_secs(30);

/// How long a dial may take while the node has another live connection. On a
/// route that works, a handshake takes a few round trips.
const STUCK_DIAL: Duration = Duration::from_secs(10);

/// The best route to a node over all of its live connections.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Link {
	/// `None` before a new connection has chosen its route
	pub method: Option<ConnectionMethod>,
	pub latency: Option<Duration>,
}

impl Link {
	/// A direct route wins over a relay, then the faster one wins.
	fn best(routes: impl IntoIterator<Item = (ConnectionMethod, Duration)>) -> Self {
		routes
			.into_iter()
			.min_by_key(|(method, latency)| (*method == ConnectionMethod::RelayProxy, *latency))
			.map(|(method, latency)| Self {
				method: Some(method),
				latency: Some(latency),
			})
			.unwrap_or_default()
	}
}

#[derive(Debug)]
struct Followed {
	id: u64,
	stable_id: usize,
	handle: WeakConnectionHandle,
}

impl Followed {
	fn live(&self) -> Option<Connection> {
		self.handle
			.upgrade()
			.filter(|connection| connection.close_reason().is_none())
	}
}

/// The live connections of every node. Holding this keeps none of them open.
#[derive(Debug, Default)]
pub struct LiveConnections {
	nodes: Mutex<Nodes>,
}

#[derive(Debug, Default)]
struct Nodes {
	next_id: u64,
	followed: HashMap<EndpointId, Vec<Followed>>,
}

impl LiveConnections {
	/// Counts `connection` until it closes. The returned future resolves then,
	/// with the reason unless iroh dropped the connection, and has to be awaited. `None` when the connection is
	/// followed already or has closed.
	pub fn follow(
		self: &std::sync::Arc<Self>,
		connection: &Connection,
	) -> Option<impl Future<Output = Option<ConnectionError>> + Send + 'static> {
		let node_id = connection.remote_id();
		let stable_id = connection.stable_id();
		let handle = connection.weak_handle();
		let watched = handle.clone();
		if connection.close_reason().is_some() {
			return None;
		}
		let id = {
			let mut nodes = self.nodes.lock().unwrap();
			nodes.next_id += 1;
			let id = nodes.next_id;
			let followed = nodes.followed.entry(node_id).or_default();
			// The number is an address in memory, so a closed connection may
			// have had the same one.
			if followed
				.iter()
				.any(|other| other.stable_id == stable_id && other.live().is_some())
			{
				return None;
			}
			followed.push(Followed {
				id,
				stable_id,
				handle,
			});
			id
		};
		let this = self.clone();
		Some(async move {
			let reason = watched.closed().await.map(|closed| closed.reason);
			this.forget(node_id, id);
			reason
		})
	}

	fn forget(&self, node_id: EndpointId, id: u64) {
		let mut nodes = self.nodes.lock().unwrap();
		if let Some(followed) = nodes.followed.get_mut(&node_id) {
			followed.retain(|connection| connection.id != id);
			if followed.is_empty() {
				nodes.followed.remove(&node_id);
			}
		}
	}

	/// How many live connections there are to a node.
	pub fn count(&self, node_id: EndpointId) -> usize {
		self.connections(node_id).len()
	}

	/// The best route to a node, `None` when no connection to it is alive.
	pub fn link(&self, node_id: EndpointId) -> Option<Link> {
		let live = self.connections(node_id);
		if live.is_empty() {
			return None;
		}
		Some(Link::best(live.iter().filter_map(selected_route)))
	}

	/// Every live connection to a node.
	pub fn connections(&self, node_id: EndpointId) -> Vec<Connection> {
		let nodes = self.nodes.lock().unwrap();
		nodes
			.followed
			.get(&node_id)
			.map(|followed| followed.iter().filter_map(Followed::live).collect())
			.unwrap_or_default()
	}
}

/// Opens a connection to a node, also to one that restarted a moment ago.
///
/// iroh sends the handshake of a new connection only over the route it chose
/// for the older ones, until the last of them closes. A node that crashed and
/// came back listens on another port, so every dial goes to the dead one while
/// its own new connection to this device is alive
/// (<https://github.com/n0-computer/iroh/issues/4600>). A dial that hangs in
/// that state closes the live connections, which clears the route. Their users
/// connect again, as after any lost connection.
pub async fn dial(
	endpoint: &Endpoint,
	live: &LiveConnections,
	node_id: EndpointId,
	alpn: &'static [u8],
) -> Result<Connection, ConnectError> {
	let mut connecting = Box::pin(endpoint.connect(node_id, alpn));
	if let Ok(connected) = tokio::time::timeout(STUCK_DIAL, &mut connecting).await {
		return connected;
	}
	let stale = live.connections(node_id);
	if stale.is_empty() {
		return connecting.await;
	}
	tracing::info!(
		%node_id,
		connections = stale.len(),
		"A dial hangs beside live connections; closing them to find a new route"
	);
	for connection in &stale {
		connection.close(0u32.into(), b"stale route");
	}
	// A new attempt: the old one waits longer and longer between its packets.
	drop(connecting);
	endpoint.connect(node_id, alpn).await
}

/// The route iroh uses for this connection, with its round-trip time.
fn selected_route(connection: &Connection) -> Option<(ConnectionMethod, Duration)> {
	let paths = connection.paths();
	let path = paths.iter().find(|path| path.is_selected())?;
	let method = match path.remote_addr() {
		TransportAddr::Ip(address) => ConnectionMethod::direct(address),
		TransportAddr::Relay(_) => ConnectionMethod::RelayProxy,
		_ => return None,
	};
	Some((method, path.rtt()))
}

#[cfg(test)]
mod tests {
	use std::sync::Arc;

	use iroh::endpoint::presets;
	use iroh::{Endpoint, RelayMode};

	use super::*;

	const ALPN: &[u8] = b"wingdrive/test/1";

	#[test]
	fn a_direct_route_wins_then_the_faster_one() {
		use ConnectionMethod::{LocalNetwork, RelayProxy, Tailscale};
		let ms = Duration::from_millis;

		assert_eq!(Link::best([]), Link::default());
		let link = Link::best([
			(RelayProxy, ms(5)),
			(Tailscale, ms(40)),
			(LocalNetwork, ms(9)),
		]);
		assert_eq!(link.method, Some(LocalNetwork));
		assert_eq!(link.latency, Some(ms(9)));
		assert_eq!(
			Link::best([(RelayProxy, ms(5))]).method,
			Some(RelayProxy),
			"a relay is a route when there is no other"
		);
	}

	async fn endpoint() -> Endpoint {
		Endpoint::builder(presets::Minimal)
			.relay_mode(RelayMode::Disabled)
			.alpns(vec![ALPN.to_vec()])
			.bind()
			.await
			.unwrap()
	}

	#[tokio::test]
	async fn a_node_is_reachable_until_its_last_connection_ends() {
		let here = endpoint().await;
		let there = endpoint().await;
		let accepting = tokio::spawn({
			let there = there.clone();
			async move {
				let mut accepted = Vec::new();
				for _ in 0..2 {
					accepted.push(there.accept().await.unwrap().await.unwrap());
				}
				accepted
			}
		});
		let first = here.connect(there.addr(), ALPN).await.unwrap();
		let second = here.connect(there.addr(), ALPN).await.unwrap();
		let _accepted = accepting.await.unwrap();
		let node = there.id();

		let live = Arc::new(LiveConnections::default());
		assert_eq!(live.link(node), None);
		let first_closed = live.follow(&first).unwrap();
		let second_closed = live.follow(&second).unwrap();
		assert!(live.follow(&first).is_none(), "followed once");
		assert_eq!(live.count(node), 2);

		first.close(7u32.into(), b"replaced");
		assert!(matches!(
			first_closed.await,
			Some(ConnectionError::LocallyClosed)
		));
		assert_eq!(live.count(node), 1);
		assert!(live.link(node).is_some());

		// Nothing else holds the second one: following it must not either.
		drop(second);
		second_closed.await;
		assert_eq!(live.count(node), 0);
		assert_eq!(live.link(node), None);
		assert!(live.follow(&first).is_none(), "closed");
	}

	#[test]
	fn a_node_that_crashed_and_came_back_can_be_dialed() {
		let runtime = || {
			tokio::runtime::Builder::new_multi_thread()
				.enable_all()
				.build()
				.unwrap()
		};
		let key = iroh::SecretKey::generate();
		let bind = |key: iroh::SecretKey| async move {
			Endpoint::builder(presets::Minimal)
				.relay_mode(RelayMode::Disabled)
				.secret_key(key)
				.alpns(vec![ALPN.to_vec()])
				.bind()
				.await
				.unwrap()
		};
		let accept = |endpoint: Endpoint| async move {
			let mut accepted = Vec::new();
			while let Some(incoming) = endpoint.accept().await {
				accepted.push(incoming.await);
			}
		};

		let (here_runtime, first_runtime, second_runtime) = (runtime(), runtime(), runtime());
		let here = here_runtime.block_on(endpoint());
		let live = Arc::new(LiveConnections::default());

		let there = first_runtime.block_on(bind(key.clone()));
		let node = there.id();
		let address = there.addr();
		first_runtime.spawn(accept(there));
		let before = here_runtime.block_on(here.connect(address, ALPN)).unwrap();
		here_runtime.spawn(live.follow(&before).unwrap());

		// It dies without a goodbye, comes back on another port and calls.
		first_runtime.shutdown_background();
		let there = second_runtime.block_on(bind(key));
		let here_address = here.addr();
		let calling = second_runtime.spawn({
			let there = there.clone();
			async move { there.connect(here_address, ALPN).await.unwrap() }
		});
		let called = here_runtime.block_on(async { here.accept().await.unwrap().await.unwrap() });
		here_runtime.spawn(live.follow(&called).unwrap());
		let _calling = second_runtime.block_on(calling).unwrap();
		second_runtime.spawn(accept(there));

		let dialed = here_runtime.block_on(async {
			tokio::time::timeout(
				STUCK_DIAL + Duration::from_secs(10),
				dial(&here, &live, node, ALPN),
			)
			.await
		});
		dialed
			.expect("still stuck on the dead route")
			.expect("the node answers");
	}
}
