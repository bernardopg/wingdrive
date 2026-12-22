//! # UTC instants
//!
//! SQLite records numeric offsets while JSON uses UTC with a Z suffix.
//! Normalize on input so calendar comparisons agree across devices.
//!
//! ```
//! let instant = wing_core::timestamp::Timestamp::from_timestamp(0, 0).unwrap();
//! assert_eq!(instant.to_rfc3339(), "1970-01-01T00:00:00+00:00");
//! ```

use std::{
	fmt,
	ops::{Add, Sub},
	str::FromStr,
	time::SystemTime,
};

use time::{Duration, OffsetDateTime};

#[derive(
	Debug,
	Clone,
	Copy,
	PartialEq,
	Eq,
	PartialOrd,
	Ord,
	Hash,
	serde::Serialize,
	serde::Deserialize,
	sea_orm::DeriveValueType,
)]
#[serde(transparent)]
#[sea_orm(
	value_type = "String",
	column_type = "TimestampWithTimeZone",
	to_str = "Timestamp::to_rfc3339"
)]
pub struct Timestamp(#[serde(with = "wing_time::timestamp")] OffsetDateTime);

impl specta::Type for Timestamp {
	fn definition(types: &mut specta::Types) -> specta::datatype::DataType {
		String::definition(types)
	}
}

impl Timestamp {
	pub fn now() -> Self {
		Self(OffsetDateTime::now_utc())
	}
	pub fn from_timestamp(seconds: i64, nanos: u32) -> Option<Self> {
		OffsetDateTime::from_unix_timestamp(seconds)
			.ok()?
			.replace_nanosecond(nanos)
			.ok()
			.map(Self)
	}
	pub fn timestamp(self) -> i64 {
		self.0.unix_timestamp()
	}
	pub fn timestamp_millis(self) -> i64 {
		self.0.unix_timestamp_nanos().div_euclid(1_000_000) as i64
	}
	pub fn signed_duration_since(self, earlier: Self) -> Duration {
		self - earlier
	}
	pub fn checked_sub_signed(self, delta: Duration) -> Option<Self> {
		self.0.checked_sub(delta).map(Self)
	}
	pub fn to_rfc3339(&self) -> String {
		wing_time::report_timestamp(self.0)
	}
	pub fn parse_from_rfc3339(raw: &str) -> Result<Self, std::io::Error> {
		wing_time::timestamp::parse(raw)
			.map(Self)
			.map_err(std::io::Error::other)
	}
	fn instant(self) -> jiff::Timestamp {
		jiff::Timestamp::from_nanosecond(self.0.unix_timestamp_nanos()).expect("UTC calendar range")
	}
	pub fn local(self) -> jiff::ZonedDateTime {
		self.instant()
			.to_zoned_datetime(jiff::tz::TimeZone::system())
	}
	pub fn format(&self, pattern: &str) -> String {
		self.instant().strftime(pattern).to_string()
	}
}

impl FromStr for Timestamp {
	type Err = std::io::Error;
	fn from_str(raw: &str) -> Result<Self, Self::Err> {
		if let Ok(t) = Self::parse_from_rfc3339(raw) {
			return Ok(t);
		}
		// SQLite CURRENT_TIMESTAMP has no offset and always represents UTC.
		let civil = raw
			.parse::<jiff::civil::DateTime>()
			.map_err(std::io::Error::other)?;
		let instant = civil
			.to_zoned_datetime(jiff::tz::TimeZone::UTC)
			.map_err(std::io::Error::other)?
			.timestamp();
		OffsetDateTime::from_unix_timestamp_nanos(instant.as_nanosecond())
			.map(Self)
			.map_err(std::io::Error::other)
	}
}
impl fmt::Display for Timestamp {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		write!(f, "{} UTC", self.instant().strftime("%Y-%m-%d %H:%M:%S%.f"))
	}
}
impl From<SystemTime> for Timestamp {
	fn from(t: SystemTime) -> Self {
		Self(t.into())
	}
}
impl From<Timestamp> for SystemTime {
	fn from(t: Timestamp) -> Self {
		t.0.into()
	}
}
impl Sub for Timestamp {
	type Output = Duration;
	fn sub(self, rhs: Self) -> Duration {
		self.0 - rhs.0
	}
}
impl Sub<Duration> for Timestamp {
	type Output = Self;
	fn sub(self, rhs: Duration) -> Self {
		Self(self.0 - rhs)
	}
}
impl Add<Duration> for Timestamp {
	type Output = Self;
	fn add(self, rhs: Duration) -> Self {
		Self(self.0 + rhs)
	}
}
impl Default for Timestamp {
	fn default() -> Self {
		Self(OffsetDateTime::UNIX_EPOCH)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use sea_orm::{ConnectionTrait, Database, DbBackend, Statement};

	#[test]
	fn wire_precision_offsets_and_negative_epoch() {
		for (input, canonical) in [
			("2024-03-01T00:30:00.123+01:00", "2024-02-29T23:30:00.123Z"),
			("2026-11-01T01:30:00-04:00", "2026-11-01T05:30:00Z"),
			("2026-11-01T01:30:00-05:00", "2026-11-01T06:30:00Z"),
			(
				"1969-12-31T23:59:59.999999999Z",
				"1969-12-31T23:59:59.999999999Z",
			),
			("2025-01-01T00:00:00.000001Z", "2025-01-01T00:00:00.000001Z"),
		] {
			let t: Timestamp = serde_json::from_value(serde_json::json!(input)).unwrap();
			assert_eq!(serde_json::to_value(t).unwrap(), canonical);
			assert_eq!(Timestamp::from(SystemTime::from(t)), t);
		}
		let t = Timestamp::from_timestamp(-1, 999_999_999).unwrap();
		assert_eq!(t.timestamp_millis(), -1);
		assert_eq!(t.format("%H:%M:%S%.3f"), "23:59:59.999");
		assert!(Timestamp::from_timestamp(i64::MAX, 0).is_none());
		assert!(serde_json::from_str::<Timestamp>(r#""2023-02-29T00:00:00Z""#).is_err());
	}

	#[tokio::test]
	async fn sqlite_reads_existing_utc_and_writes_numeric_offset() {
		let db = Database::connect("sqlite::memory:").await.unwrap();
		let value = Timestamp::from_timestamp(0, 123_456_000).unwrap();
		let row=db.query_one_raw(Statement::from_sql_and_values(DbBackend::Sqlite,
 "SELECT '1970-01-01 00:00:00' AS old, '1969-12-31T19:00:00.123456-05:00' AS offset_time, ? AS written, NULL AS absent",
 [value.into()])).await.unwrap().unwrap();
		assert_eq!(
			row.try_get::<Timestamp>("", "old").unwrap(),
			Timestamp::default()
		);
		assert_eq!(row.try_get::<Timestamp>("", "offset_time").unwrap(), value);
		assert_eq!(
			row.try_get::<String>("", "written").unwrap(),
			"1970-01-01T00:00:00.123456+00:00"
		);
		assert_eq!(
			row.try_get::<Option<Timestamp>>("", "absent").unwrap(),
			None
		);
	}
}
