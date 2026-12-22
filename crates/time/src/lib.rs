//! # UTC timestamps
//!
//! Keep existing report and adapter formats stable across date library changes.
//!
//! ```
//! assert!(wing_time::now_rfc3339().ends_with("+00:00"));
//! ```

use time::OffsetDateTime;

pub mod timestamp;

/// UTC with the numeric offset used in reports, source status and adapter locks.
pub fn now_rfc3339() -> String {
	report_timestamp(OffsetDateTime::now_utc())
}

/// Format a stored instant with the same precision as new reports.
pub fn report_timestamp(instant: OffsetDateTime) -> String {
	let utc = instant.to_offset(time::UtcOffset::UTC);
	let (hour, minute, second, nanos) = utc.to_hms_nano();
	// Existing writers use the shortest exact group of three fractional digits.
	let fraction = match nanos {
		0 => String::new(),
		n if n.is_multiple_of(1_000_000) => format!(".{:03}", n / 1_000_000),
		n if n.is_multiple_of(1_000) => format!(".{:06}", n / 1_000),
		n => format!(".{n:09}"),
	};
	format!(
		"{}T{hour:02}:{minute:02}:{second:02}{fraction}+00:00",
		utc.date()
	)
}

/// The signed adapter index uses whole seconds and a literal Z.
pub fn index_timestamp() -> String {
	let now = OffsetDateTime::now_utc();
	let (h, m, s) = now.to_hms();
	format!("{}T{h:02}:{m:02}:{s:02}Z", now.date())
}

/// UTC suffix for adapter backups, sortable and valid on Windows.
pub fn backup_suffix() -> String {
	let now = OffsetDateTime::now_utc();
	let (year, month, day) = now.to_calendar_date();
	let (h, m, s) = now.to_hms();
	format!("{year:04}{:02}{day:02}_{h:02}{m:02}{s:02}", month as u8)
}

#[cfg(test)]
mod tests {
	use super::*;
	use time::format_description::well_known::Rfc3339;

	#[test]
	fn legacy_offsets_round_trip_without_losing_precision() {
		for (input, expected) in [
			("2024-02-29T23:59:59Z", "2024-02-29T23:59:59+00:00"),
			(
				"2024-03-01T00:15:00.010+05:30",
				"2024-02-29T18:45:00.010+00:00",
			),
			(
				"2024-03-10T01:59:59.123400-05:00",
				"2024-03-10T06:59:59.123400+00:00",
			),
			(
				"2024-03-10T03:00:00.000000001-04:00",
				"2024-03-10T07:00:00.000000001+00:00",
			),
			("2024-11-03T01:30:00-04:00", "2024-11-03T05:30:00+00:00"),
			("2024-11-03T01:30:00-05:00", "2024-11-03T06:30:00+00:00"),
		] {
			let instant = OffsetDateTime::parse(input, &Rfc3339).unwrap();
			let output = report_timestamp(instant);
			assert_eq!(output, expected);
			assert_eq!(OffsetDateTime::parse(&output, &Rfc3339).unwrap(), instant);
		}
	}

	#[test]
	fn index_and_backup_keep_distinct_formats() {
		let index = index_timestamp();
		assert_eq!(index.len(), 20);
		assert!(index.ends_with('Z'));
		assert!(OffsetDateTime::parse(&index, &Rfc3339).is_ok());
		let suffix = backup_suffix();
		assert_eq!(suffix.len(), 15);
		assert_eq!(&suffix[8..9], "_");
		assert!(suffix.replace('_', "").bytes().all(|b| b.is_ascii_digit()));
	}
}
