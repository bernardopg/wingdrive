//! Output rendering and export.

mod condensed;
mod json;
mod markdown;
mod phase_summary;

pub use condensed::generate_condensed_timeline;
pub use json::export_json;
pub use markdown::generate_markdown_report;
pub use phase_summary::generate_phase_summary;

fn clock(t: time::OffsetDateTime) -> String {
	let (h, m, s) = t.to_hms();
	format!("{h:02}:{m:02}:{s:02}")
}

fn millis(t: time::OffsetDateTime) -> String {
	format!("{}.{:03}", clock(t), t.millisecond())
}

fn date_time(t: time::OffsetDateTime) -> String {
	format!("{} {}", t.date(), clock(t))
}
