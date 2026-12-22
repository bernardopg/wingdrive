//! # UTC log timestamps
//!
//! Log JSON uses Z while SQLite reports store a numeric UTC offset.

use serde::{Deserialize, Deserializer, Serializer};
use time::{format_description::well_known::Rfc3339, OffsetDateTime, UtcOffset};

pub fn parse(raw: &str) -> Result<OffsetDateTime, time::error::Parse> {
	OffsetDateTime::parse(raw, &Rfc3339).map(|t| t.to_offset(UtcOffset::UTC))
}

fn json(t: OffsetDateTime) -> String {
	wing_time::report_timestamp(t).replace("+00:00", "Z")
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

#[test]
fn round_trip_legacy_timeline() {
	use crate::analysis::Timeline;
	let data = r#"{"start":"2024-03-01T01:00:00.120+02:00","end":"2024-03-01T00:00:00.000001Z","buckets":[]}"#;
	let timeline: Timeline = serde_json::from_str(data).unwrap();
	let result = serde_json::to_value(timeline).unwrap();
	assert_eq!(result["start"], "2024-02-29T23:00:00.120Z");
	assert_eq!(result["end"], "2024-03-01T00:00:00.000001Z");
}
