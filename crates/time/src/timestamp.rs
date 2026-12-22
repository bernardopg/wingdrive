//! # UTC wire timestamps
//!
//! Wire JSON uses Z while SQLite reports store a numeric UTC offset.

use serde::{Deserialize, Deserializer, Serializer};
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

/// Parse a wire instant and normalize offsets before comparing calendar dates.
pub fn parse(raw: &str) -> Result<OffsetDateTime, &'static str> {
	OffsetDateTime::parse(raw, &Rfc3339)
		.map_err(|_| "invalid RFC 3339 timestamp")?
		.checked_to_offset(UtcOffset::UTC)
		.ok_or("timestamp outside the UTC calendar range")
}

fn json(t: OffsetDateTime) -> String {
	crate::report_timestamp(t).replace("+00:00", "Z")
}

pub fn serialize<S: Serializer>(t: &OffsetDateTime, s: S) -> Result<S::Ok, S::Error> {
	s.serialize_str(&json(*t))
}

pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<OffsetDateTime, D::Error> {
	parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
}

pub mod optional {
	use super::*;

	pub fn serialize<S: Serializer>(t: &Option<OffsetDateTime>, s: S) -> Result<S::Ok, S::Error> {
		match t {
			Some(t) => s.serialize_some(&json(*t)),
			None => s.serialize_none(),
		}
	}

	pub fn deserialize<'de, D: Deserializer<'de>>(
		d: D,
	) -> Result<Option<OffsetDateTime>, D::Error> {
		Option::<String>::deserialize(d)?
			.as_deref()
			.map(parse)
			.transpose()
			.map_err(serde::de::Error::custom)
	}
}
