//! # Frames on the guest stream
//!
//! Every message is a 4-byte big-endian length followed by that many bytes of JSON, the framing
//! the pairing protocol already uses. File bytes are not JSON: a `read_range_ok` or
//! `read_range_chunk` header announces `bytes`, and exactly that many raw bytes follow it on the
//! stream without a length prefix of their own.

use serde::de::DeserializeOwned;
use serde::Serialize;
use thiserror::Error;

/// Largest JSON frame either side accepts.
pub const MAX_FRAME_LEN: usize = 1024 * 1024;

/// Size of the raw chunks the core sends when the viewer asks for a range up to the end of file.
pub const RAW_CHUNK_LEN: usize = 1024 * 1024;

/// Why a frame could not be written or read.
#[derive(Debug, Error)]
pub enum FrameError {
	#[error("frame of {0} bytes is larger than the {MAX_FRAME_LEN} byte limit")]
	TooLarge(usize),
	#[error("frame is not valid JSON for this message: {0}")]
	Json(#[from] serde_json::Error),
}

/// Serializes `message` with its length prefix.
pub fn encode_frame<T: Serialize>(message: &T) -> Result<Vec<u8>, FrameError> {
	let body = serde_json::to_vec(message)?;
	if body.len() > MAX_FRAME_LEN {
		return Err(FrameError::TooLarge(body.len()));
	}
	let mut frame = Vec::with_capacity(4 + body.len());
	frame.extend_from_slice(&(body.len() as u32).to_be_bytes());
	frame.extend_from_slice(&body);
	Ok(frame)
}

/// Reads the body length from a frame prefix, before allocating for the body.
pub fn frame_len(prefix: [u8; 4]) -> Result<usize, FrameError> {
	let len = u32::from_be_bytes(prefix) as usize;
	if len > MAX_FRAME_LEN {
		return Err(FrameError::TooLarge(len));
	}
	Ok(len)
}

/// Parses a frame body (the bytes after the prefix).
pub fn decode_frame<T: DeserializeOwned>(body: &[u8]) -> Result<T, FrameError> {
	Ok(serde_json::from_slice(body)?)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::guest::{GuestRequest, GuestResponse};

	#[test]
	fn a_frame_round_trips() {
		let request = GuestRequest::ListContents { path: "/".into() };
		let frame = encode_frame(&request).unwrap();
		let len = frame_len(frame[..4].try_into().unwrap()).unwrap();
		assert_eq!(len, frame.len() - 4);
		assert_eq!(decode_frame::<GuestRequest>(&frame[4..]).unwrap(), request);
	}

	#[test]
	fn oversized_frames_are_refused_before_reading() {
		let prefix = ((MAX_FRAME_LEN + 1) as u32).to_be_bytes();
		assert!(matches!(frame_len(prefix), Err(FrameError::TooLarge(_))));
		let huge = GuestResponse::Error {
			code: crate::guest::GuestErrorCode::Internal,
			message: "x".repeat(MAX_FRAME_LEN),
		};
		assert!(matches!(encode_frame(&huge), Err(FrameError::TooLarge(_))));
	}
}
