//! # Frames on a peer stream
//!
//! Every peer protocol sends a message as a 4-byte big-endian length and that
//! many bytes. The length comes from the other device, so [`read_frame`] checks
//! it against a limit before it allocates, and then lets the buffer grow with
//! the bytes that arrive. A device that announces a frame and never sends it
//! costs no memory and loses its stream after [`STALL_LIMIT`].
//!
//! A refused frame ends its own stream. The bytes behind it cannot be told apart
//! from the next length, while the connection carries on with other streams.
//!
//! The limits come from the largest message a device of 2.0.0 or later sends.
//! What a peer may send unasked is held to [`MAX_MESSAGE`]. An answer to a
//! request of this device may be larger, because the request chose it.

use std::time::Duration;

use serde::{Deserialize, Deserializer};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

const MIB: usize = 1024 * 1024;

/// Largest frame a peer may send unasked. The largest valid one is a request with
/// 2000 paths, or a sync batch of 200 records.
pub(crate) const MAX_MESSAGE: usize = 16 * MIB;

/// Largest message about access to a library: 2 MiB of records, which JSON makes
/// twice as long at most, and the digests of 80,000 other ones. That is ten keys
/// that signed all they may. A larger set of records travels in parts.
pub(crate) const MAX_ACCESS: usize = 12 * MIB;

/// Largest list of the files in a folder, as the answer to a pull. A path takes
/// about 100 bytes, so this holds [`MAX_FOLDER_ITEMS`] of the usual length.
pub(crate) const MAX_FOLDER_LIST: usize = 256 * MIB;

/// Most folders, and most files, in one folder list. A path of one letter takes 2
/// bytes in the frame and about 50 in memory, so the size alone does not bound it.
pub(crate) const MAX_FOLDER_ITEMS: usize = 4_000_000;

/// Largest job event of a device this one subscribed to. The report of a duplicate
/// search names every copy, which is about 200 bytes for each.
pub(crate) const MAX_JOB_EVENT: usize = 64 * MIB;

/// How long a frame that began may go without a single byte. A lost connection
/// ends sooner, so only a peer that holds the rest back gets here.
const STALL_LIMIT: Duration = Duration::from_secs(60);

/// First allocation for a body. A file chunk of 64 KiB takes up to 128 KiB, so it
/// never grows.
const FIRST_ALLOCATION: usize = 256 * 1024;

/// Why a frame was not read or not sent.
#[derive(Debug, thiserror::Error)]
pub(crate) enum FrameError {
	#[error("Frame of {size} bytes exceeds the {limit} byte limit")]
	TooLarge { size: usize, limit: usize },
	#[error("The stream ended in the middle of a frame")]
	Truncated,
	#[error("No data for {}s in the middle of a frame", STALL_LIMIT.as_secs())]
	Stalled,
	#[error(transparent)]
	Io(#[from] std::io::Error),
}

impl From<FrameError> for crate::service::network::NetworkingError {
	fn from(error: FrameError) -> Self {
		match error {
			FrameError::TooLarge { .. } => Self::Protocol(error.to_string()),
			_ => Self::Transport(error.to_string()),
		}
	}
}

/// Reads one frame of at most `limit` bytes. `None` when the stream ended before
/// the frame began, which is how a peer says that it has nothing more to send.
///
/// The wait for the first byte has no limit: a stream may stay open while a person
/// answers a pairing prompt or a sender reads a slow disk.
pub(crate) async fn read_frame<R>(recv: &mut R, limit: usize) -> Result<Option<Vec<u8>>, FrameError>
where
	R: AsyncRead + Unpin + ?Sized,
{
	let mut length = [0u8; 4];
	let first = recv.read(&mut length).await?;
	if first == 0 {
		return Ok(None);
	}
	let mut have = first;
	while have < length.len() {
		have += arrived(recv.read(&mut length[have..])).await?;
	}

	let size = u32::from_be_bytes(length) as usize;
	if size > limit {
		return Err(FrameError::TooLarge { size, limit });
	}

	let mut body = Vec::new();
	while body.len() < size {
		let missing = size - body.len();
		if body.len() == body.capacity() {
			body.reserve_exact(missing.min(body.len().max(FIRST_ALLOCATION)));
		}
		let mut rest = (&mut *recv).take(missing as u64);
		arrived(rest.read_buf(&mut body)).await?;
	}
	Ok(Some(body))
}

/// Waits for the next bytes of a frame that began.
async fn arrived(
	read: impl std::future::Future<Output = std::io::Result<usize>>,
) -> Result<usize, FrameError> {
	match tokio::time::timeout(STALL_LIMIT, read).await {
		Ok(Ok(0)) => Err(FrameError::Truncated),
		Ok(Ok(count)) => Ok(count),
		Ok(Err(error)) => Err(error.into()),
		Err(_) => Err(FrameError::Stalled),
	}
}

/// Writes one frame, unless it is one that the receiver refuses.
pub(crate) async fn write_frame<W>(
	send: &mut W,
	body: &[u8],
	limit: usize,
) -> Result<(), FrameError>
where
	W: AsyncWrite + Unpin + ?Sized,
{
	check_size(body, limit)?;
	send.write_all(&(body.len() as u32).to_be_bytes()).await?;
	send.write_all(body).await?;
	Ok(send.flush().await?)
}

/// Refuses a body over `limit`, for a sender that has to know before it opens a stream.
pub(crate) fn check_size(body: &[u8], limit: usize) -> Result<(), FrameError> {
	if body.len() > limit {
		return Err(FrameError::TooLarge {
			size: body.len(),
			limit,
		});
	}
	Ok(())
}

/// Reads a list of at most [`MAX_FOLDER_ITEMS`] paths.
pub(crate) fn folder_items<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
	D: Deserializer<'de>,
{
	struct Items(usize);

	impl<'de> serde::de::Visitor<'de> for Items {
		type Value = Vec<String>;

		fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
			write!(formatter, "at most {} paths", self.0)
		}

		fn visit_seq<A>(self, mut items: A) -> Result<Self::Value, A::Error>
		where
			A: serde::de::SeqAccess<'de>,
		{
			let mut paths = Vec::new();
			while let Some(path) = items.next_element()? {
				if paths.len() == self.0 {
					return Err(serde::de::Error::invalid_length(self.0 + 1, &self));
				}
				paths.push(path);
			}
			Ok(paths)
		}
	}

	deserializer.deserialize_seq(Items(MAX_FOLDER_ITEMS))
}

/// Memory that parsing `json` into a [`serde_json::Value`] takes, without its text.
///
/// An object holds its first fields in one block of about 630 bytes, so `{"":0}`
/// takes a hundred times its own size. The text is only scanned, not checked.
pub(crate) fn tree_size(json: &[u8]) -> u64 {
	const CONTAINER: u64 = 640;
	const VALUE: u64 = 64;

	let mut size = 0;
	let mut bytes = json.iter();
	while let Some(byte) = bytes.next() {
		match byte {
			b'{' | b'[' => size += CONTAINER,
			b',' => size += VALUE,
			b'"' => {
				while let Some(byte) = bytes.next() {
					match byte {
						b'\\' => {
							bytes.next();
						}
						b'"' => break,
						_ => {}
					}
				}
			}
			_ => {}
		}
	}
	size
}

/// Most memory that JSON of a peer may take for each of its bytes. Rows of a library
/// stay below 13, see `the_largest_sync_answers_fit_their_limits`.
pub(crate) const MAX_TREE_FACTOR: u64 = 16;

/// What JSON may take on top of that. It is for a list of small items that is no tree at
/// all, such as the empty folders of a Wingdrop.
const TREE_ALLOWANCE: u64 = 256 * MIB as u64;

/// Parses JSON of a peer that holds free-form values, unless it would take far more
/// memory than its own size.
///
/// With the allowance on top, a message nobody asked for takes 512 MiB at most, where
/// `{"":0}` over and over would take 1.5 GiB.
pub(crate) fn parse_json<'de, T: Deserialize<'de>>(json: &'de [u8]) -> serde_json::Result<T> {
	if tree_size(json) > json.len() as u64 * MAX_TREE_FACTOR + TREE_ALLOWANCE {
		return Err(serde::de::Error::custom(format!(
			"{} bytes of JSON hold too many small values",
			json.len()
		)));
	}
	serde_json::from_slice(json)
}

/// Whether a part has a place in an answer
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(crate) enum Fit {
	/// It has, and the place is taken now
	Taken,
	/// It has to wait for the next answer
	Full,
	/// It has no place in any answer
	Never,
}

/// What is left in an answer that is put together from parts.
///
/// A receiver refuses a frame over its limit and JSON that [`parse_json`] refuses. A sender
/// that asks here before it adds a part never builds such an answer, so it never has to cut
/// one that already says where the next answer starts.
#[derive(Debug, Clone)]
pub(crate) struct Room {
	/// Bytes of an answer that has nothing in it yet
	empty: usize,
	bytes: usize,
	/// Part of [`TREE_ALLOWANCE`] that is left
	small_values: u64,
}

impl Room {
	/// Everything around the parts: names of fields, IDs and brackets.
	const ENVELOPE: usize = 4096;

	/// An empty answer of at most `limit` bytes.
	pub(crate) fn new(limit: usize) -> Self {
		let empty = limit.saturating_sub(Self::ENVELOPE);
		Self {
			empty,
			bytes: empty,
			small_values: TREE_ALLOWANCE - Self::ENVELOPE as u64 * MAX_TREE_FACTOR,
		}
	}

	/// The same answer in a frame of which only `bytes` are left.
	pub(crate) fn within(mut self, bytes: usize) -> Self {
		self.bytes = self.bytes.min(bytes.saturating_sub(Self::ENVELOPE));
		self
	}

	/// Bytes that are left.
	pub(crate) fn bytes(&self) -> usize {
		self.bytes
	}

	/// Whether a part of at least `bytes` has no place even in an empty answer.
	pub(crate) fn never_fits(&self, bytes: usize) -> bool {
		bytes >= self.empty
	}

	/// Takes the place of one part and of the comma after it.
	pub(crate) fn take(&mut self, json: &[u8]) -> Fit {
		const COMMA: u64 = 64;

		let size = json.len() + 1;
		let small_values = (tree_size(json) + COMMA).saturating_sub(size as u64 * MAX_TREE_FACTOR);
		if self.never_fits(json.len()) || small_values > Self::new(0).small_values {
			return Fit::Never;
		}
		if size > self.bytes || small_values > self.small_values {
			return Fit::Full;
		}
		self.bytes -= size;
		self.small_values -= small_values;
		Fit::Taken
	}
}

#[cfg(test)]
mod tests {
	use tokio::io::duplex;

	use super::*;

	fn frame(body: &[u8]) -> Vec<u8> {
		let mut frame = (body.len() as u32).to_be_bytes().to_vec();
		frame.extend_from_slice(body);
		frame
	}

	#[tokio::test]
	async fn frames_up_to_the_limit_arrive_one_after_the_other() {
		// Larger than the first allocation, so the buffer has to grow.
		let large: Vec<u8> = (0..FIRST_ALLOCATION * 5 + 3).map(|i| i as u8).collect();
		let (mut client, mut server) = duplex(1000);
		let sent = large.clone();
		let writing = tokio::spawn(async move {
			for body in [sent.as_slice(), b"", b"last"] {
				write_frame(&mut client, body, sent.len()).await.unwrap();
			}
		});
		let limit = large.len();
		assert_eq!(read_frame(&mut server, limit).await.unwrap(), Some(large));
		assert_eq!(
			read_frame(&mut server, limit).await.unwrap(),
			Some(Vec::new())
		);
		assert_eq!(
			read_frame(&mut server, limit).await.unwrap(),
			Some(b"last".to_vec())
		);
		assert_eq!(read_frame(&mut server, limit).await.unwrap(), None);
		writing.await.unwrap();
	}

	#[tokio::test]
	async fn a_frame_over_the_limit_is_refused_while_the_stream_is_open() {
		for size in [11, u32::MAX] {
			let (mut client, mut server) = duplex(64);
			client.write_all(&size.to_be_bytes()).await.unwrap();
			assert!(matches!(
				read_frame(&mut server, 10).await,
				Err(FrameError::TooLarge { limit: 10, .. })
			));
		}
		let mut sent = Vec::new();
		assert!(matches!(
			write_frame(&mut sent, &[0; 11], 10).await,
			Err(FrameError::TooLarge { size: 11, .. })
		));
		assert!(sent.is_empty(), "nothing leaves before the check");
	}

	#[tokio::test]
	async fn a_cut_frame_is_an_error_at_every_byte() {
		let whole = frame(b"body");
		assert!(read_frame(&mut &whole[..0], 10).await.unwrap().is_none());
		for end in 1..whole.len() {
			assert!(
				matches!(
					read_frame(&mut &whole[..end], 10).await,
					Err(FrameError::Truncated)
				),
				"cut after {end} bytes"
			);
		}
		assert_eq!(
			read_frame(&mut whole.as_slice(), 10).await.unwrap(),
			Some(b"body".to_vec())
		);
	}

	#[tokio::test(start_paused = true)]
	async fn a_peer_that_holds_the_rest_back_loses_the_stream() {
		for sent in [&[0u8, 0][..], &frame(b"body")[..6]] {
			let (mut client, mut server) = duplex(64);
			client.write_all(sent).await.unwrap();
			let reading = tokio::time::timeout(STALL_LIMIT * 2, read_frame(&mut server, 10));
			assert!(matches!(reading.await, Ok(Err(FrameError::Stalled))));
		}
	}

	#[tokio::test(start_paused = true)]
	async fn a_slow_frame_and_a_quiet_stream_are_not_stalled() {
		let (mut client, mut server) = duplex(64);
		let writing = tokio::spawn(async move {
			for byte in frame(b"slow") {
				tokio::time::sleep(STALL_LIMIT - Duration::from_secs(1)).await;
				client.write_all(&[byte]).await.unwrap();
			}
			client
		});
		assert_eq!(
			read_frame(&mut server, 10).await.unwrap(),
			Some(b"slow".to_vec())
		);
		let _client = writing.await.unwrap();
		let quiet = tokio::time::timeout(STALL_LIMIT * 10, read_frame(&mut server, 10));
		assert!(quiet.await.is_err(), "the next frame may take its time");
	}

	#[test]
	fn a_list_of_four_billion_paths_is_refused_by_what_it_holds() {
		#[derive(Debug, Deserialize)]
		struct Listing(#[serde(deserialize_with = "folder_items")] Vec<String>);

		// The count is a claim: an array of 4 billion items with two in it.
		let mut claimed = vec![0xdd, 0xff, 0xff, 0xff, 0xff];
		claimed.extend_from_slice(b"\xa1a\xa1b");
		assert!(rmp_serde::from_slice::<Listing>(&claimed).is_err());

		let listing = |count: usize| {
			let mut bytes = vec![0xdd];
			bytes.extend_from_slice(&(count as u32).to_be_bytes());
			bytes.resize(bytes.len() + count, 0xa0);
			rmp_serde::from_slice::<Listing>(&bytes)
		};
		assert_eq!(listing(MAX_FOLDER_ITEMS).unwrap().0.len(), MAX_FOLDER_ITEMS);
		let error = listing(MAX_FOLDER_ITEMS + 1).unwrap_err().to_string();
		assert!(error.contains("at most 4000000 paths"), "{error}");
	}

	#[test]
	fn json_that_explodes_in_memory_is_refused() {
		let list = |item: &str, count| format!("[{}0]", format!("{item},").repeat(count));
		let parse = |json: String| parse_json::<serde_json::Value>(json.as_bytes());
		for item in [r#"{"":0}"#, "[0]", "[[]]"] {
			let json = list(item, MAX_MESSAGE / 8);
			assert!(
				json.len() < MAX_MESSAGE,
				"the size alone does not refuse it"
			);
			let error = parse(json).unwrap_err().to_string();
			assert!(error.contains("too many small values"), "{error}");
		}
		// Text is not structure, whatever it looks like.
		let text = list(r#"{\"\":0}\\"#, MAX_MESSAGE / 12).replace(['[', ']'], "\"");
		assert!(parse(text).is_ok());
		let empty_folder = r#"[0,"a/short/path"]"#;
		assert!(parse(list(empty_folder, 300_000)).is_ok());
	}

	#[test]
	fn an_answer_that_was_filled_by_room_is_never_refused() {
		let text = |length: usize| format!("\"{}\"", "x".repeat(length));
		let limit = Room::ENVELOPE + 1000;
		let mut room = Room::new(limit);
		assert_eq!(room.take(text(500).as_bytes()), Fit::Taken);
		assert_eq!(room.take(text(500).as_bytes()), Fit::Full);
		assert_eq!(room.bytes(), 1000 - 503);
		assert_eq!(room.take(text(494).as_bytes()), Fit::Taken);
		assert_eq!(room.bytes(), 0);
		// It can wait for ever: no answer has more than 1000 bytes.
		assert_eq!(room.take(text(1000).as_bytes()), Fit::Never);
		assert!(room.never_fits(1000) && !room.never_fits(999));
		let mut beside = Room::new(limit).within(limit - 600);
		assert_eq!(beside.take(text(500).as_bytes()), Fit::Full);
		assert_eq!(Room::new(limit).within(10).bytes(), 0);

		// Small values count as the receiver counts them, over all parts together.
		let part = format!("[{}0]", r#"{"":0},"#.repeat(1_000_000));
		let mut room = Room::new(MAX_MESSAGE * 16);
		let mut parts = Vec::new();
		let last = loop {
			match room.take(part.as_bytes()) {
				Fit::Taken => parts.push(part.as_str()),
				other => break other,
			}
			assert!(parts.len() < 100);
		};
		assert_eq!(last, Fit::Never, "one part alone is refused");
		assert!(parse_json::<serde::de::IgnoredAny>(part.as_bytes()).is_err());

		let part = format!("[{}0]", r#"{"":0},"#.repeat(200_000));
		let last = loop {
			match room.take(part.as_bytes()) {
				Fit::Taken => parts.push(part.as_str()),
				other => break other,
			}
		};
		assert_eq!((last, parts.is_empty()), (Fit::Full, false));
		let whole = format!("[{}]", parts.join(","));
		assert!(parse_json::<serde::de::IgnoredAny>(whole.as_bytes()).is_ok());
	}
}
