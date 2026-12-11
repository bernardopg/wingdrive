//! # Share tokens
//!
//! A token is the only secret a public link carries: 128 bits from the operating system's random
//! source, written as 26 characters of lowercase Crockford base32. Crockford's alphabet leaves out
//! `i`, `l`, `o` and `u`, so a token read aloud or copied by hand cannot mix up `1`/`l` or `0`/`o`.
//! The canonical form is lowercase because it is part of a URL path and the registry looks it up
//! as an exact string; parsing accepts uppercase too and always prints lowercase.

use std::borrow::Cow;
use std::fmt;
use std::str::FromStr;

use schemars::{json_schema, JsonSchema, Schema, SchemaGenerator};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use thiserror::Error;

/// Characters of an encoded token.
pub const TOKEN_LEN: usize = 26;

const ALPHABET: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

/// Regular expression of a canonical token, shared with the JSON Schema.
pub const TOKEN_PATTERN: &str = "^[0-7][0-9a-hjkmnp-tv-z]{25}$";

/// A public share token.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShareToken([u8; 16]);

/// Why a string is not a share token.
#[derive(Debug, Error, PartialEq, Eq)]
pub enum TokenError {
	#[error("a share token has {TOKEN_LEN} characters, this one has {0}")]
	Length(usize),
	#[error("'{0}' is not a character of a share token")]
	Character(char),
	#[error("the share token is larger than 128 bits")]
	Overflow,
}

impl ShareToken {
	/// Draws a new token from the operating system's random source.
	pub fn generate() -> Result<Self, getrandom::Error> {
		let mut bytes = [0u8; 16];
		getrandom::fill(&mut bytes)?;
		Ok(Self(bytes))
	}

	pub const fn from_bytes(bytes: [u8; 16]) -> Self {
		Self(bytes)
	}

	pub const fn as_bytes(&self) -> &[u8; 16] {
		&self.0
	}

	/// The public link of this share on `origin`, for example `https://wingdrive.app/s/<token>`.
	pub fn url(&self, origin: &str) -> String {
		format!("{}/s/{}", origin.trim_end_matches('/'), self)
	}
}

impl fmt::Display for ShareToken {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let value = u128::from_be_bytes(self.0);
		let mut out = [0u8; TOKEN_LEN];
		for (index, slot) in out.iter_mut().enumerate() {
			let shift = 5 * (TOKEN_LEN - 1 - index);
			*slot = ALPHABET[((value >> shift) & 31) as usize];
		}
		// The alphabet is ASCII, so this never fails.
		f.write_str(std::str::from_utf8(&out).map_err(|_| fmt::Error)?)
	}
}

// A token grants access, so debug output keeps only enough to tell two tokens apart.
impl fmt::Debug for ShareToken {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		let text = self.to_string();
		write!(f, "ShareToken({}…)", &text[..4])
	}
}

impl FromStr for ShareToken {
	type Err = TokenError;

	fn from_str(text: &str) -> Result<Self, Self::Err> {
		let count = text.chars().count();
		if count != TOKEN_LEN {
			return Err(TokenError::Length(count));
		}
		let mut value: u128 = 0;
		for (index, character) in text.chars().enumerate() {
			let lower = character.to_ascii_lowercase();
			let digit = ALPHABET
				.iter()
				.position(|&known| known as char == lower)
				.ok_or(TokenError::Character(character))? as u128;
			// 26 characters hold 130 bits; the first one may only carry the top 3 of 128.
			if index == 0 && digit > 7 {
				return Err(TokenError::Overflow);
			}
			value = (value << 5) | digit;
		}
		Ok(Self(value.to_be_bytes()))
	}
}

impl Serialize for ShareToken {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.collect_str(self)
	}
}

impl<'de> Deserialize<'de> for ShareToken {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		let text = Cow::<str>::deserialize(deserializer)?;
		text.parse().map_err(serde::de::Error::custom)
	}
}

impl JsonSchema for ShareToken {
	fn schema_name() -> Cow<'static, str> {
		"ShareToken".into()
	}

	fn json_schema(_generator: &mut SchemaGenerator) -> Schema {
		json_schema!({
			"type": "string",
			"pattern": TOKEN_PATTERN,
			"minLength": TOKEN_LEN,
			"maxLength": TOKEN_LEN,
			"description": "128 random bits as 26 characters of lowercase Crockford base32."
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn the_extremes_round_trip() {
		for bytes in [[0u8; 16], [0xff; 16]] {
			let token = ShareToken::from_bytes(bytes);
			let text = token.to_string();
			assert_eq!(text.len(), TOKEN_LEN);
			assert_eq!(text.parse::<ShareToken>().unwrap(), token);
		}
		assert_eq!(ShareToken::from_bytes([0; 16]).to_string(), "0".repeat(26));
		assert_eq!(
			ShareToken::from_bytes([0xff; 16]).to_string(),
			format!("7{}", "z".repeat(25))
		);
	}

	#[test]
	fn generated_tokens_match_the_schema_pattern() {
		for _ in 0..256 {
			let text = ShareToken::generate().unwrap().to_string();
			let mut chars = text.chars();
			assert!(('0'..='7').contains(&chars.next().unwrap()), "{text}");
			assert!(chars.all(|c| ALPHABET.contains(&(c as u8))), "{text}");
		}
	}

	#[test]
	fn uppercase_parses_to_the_same_token() {
		let token = ShareToken::generate().unwrap();
		let upper = token.to_string().to_ascii_uppercase();
		assert_eq!(upper.parse::<ShareToken>().unwrap(), token);
	}

	#[test]
	fn bad_tokens_are_rejected_with_a_reason() {
		assert_eq!("abc".parse::<ShareToken>(), Err(TokenError::Length(3)));
		let with_l = format!("0{}l", "0".repeat(24));
		assert_eq!(
			with_l.parse::<ShareToken>(),
			Err(TokenError::Character('l'))
		);
		let too_big = format!("8{}", "0".repeat(25));
		assert_eq!(too_big.parse::<ShareToken>(), Err(TokenError::Overflow));
		let multibyte = format!("é{}", "0".repeat(25));
		assert_eq!(
			multibyte.parse::<ShareToken>(),
			Err(TokenError::Character('é'))
		);
	}

	#[test]
	fn debug_output_does_not_reveal_the_token() {
		let token = ShareToken::generate().unwrap();
		let debug = format!("{token:?}");
		assert!(!debug.contains(&token.to_string()), "{debug}");
	}
}
