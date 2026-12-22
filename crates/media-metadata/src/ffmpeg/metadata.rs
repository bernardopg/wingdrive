use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use specta::Type;
use time::OffsetDateTime;

#[derive(Default, Debug, Serialize, Deserialize, Type)]
pub struct Metadata {
	pub album: Option<String>,
	pub album_artist: Option<String>,
	pub artist: Option<String>,
	pub comment: Option<String>,
	pub composer: Option<String>,
	pub copyright: Option<String>,
	#[serde(default, with = "wing_time::timestamp::optional")]
	#[specta(type = Option<String>)]
	pub creation_time: Option<OffsetDateTime>,
	#[serde(default, with = "wing_time::timestamp::optional")]
	#[specta(type = Option<String>)]
	pub date: Option<OffsetDateTime>,
	pub disc: Option<u32>,
	pub encoder: Option<String>,
	pub encoded_by: Option<String>,
	pub filename: Option<String>,
	pub genre: Option<String>,
	pub language: Option<String>,
	pub performer: Option<String>,
	pub publisher: Option<String>,
	pub service_name: Option<String>,
	pub service_provider: Option<String>,
	pub title: Option<String>,
	pub track: Option<u32>,
	pub variant_bit_rate: Option<u32>,
	pub custom: HashMap<String, String>,
}

#[test]
fn timestamps_preserve_legacy_json_and_missing_fields() {
	let value = serde_json::json!({
		"custom": {},
		"creation_time": "2024-03-01T00:30:00.120000-03:30"
	});
	let decoded: Metadata = serde_json::from_value(value).unwrap();
	let output = serde_json::to_value(decoded).unwrap();
	assert_eq!(output["creation_time"], "2024-03-01T04:00:00.120Z");
	assert!(output["date"].is_null());
	assert!(serde_json::from_value::<Metadata>(serde_json::json!({
		"custom": {}, "date": "not a timestamp"
	}))
	.is_err());
}
