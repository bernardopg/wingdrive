//! # Medium of a volume
//!
//! Detection collects [`ClassSignal`]s, the facts that a person can read, and [`conclude`] turns
//! them into a [`DiskType`] with a [`ClassConfidence`]. Nothing else takes part, so the signals on
//! the screen are the whole reason for the suggestion. The choice of the user is not a signal: it
//! lives in [`Volume::user_class`](crate::domain::Volume) and wins without touching the suggestion.
//!
//! A disk behind a USB bridge or in a virtual machine may never have been asked what it is. The
//! kernel then answers with a default, so an answer counts only as much as the connection allows.
//!
//! ## Example
//! ```rust
//! use wing_core::volume::{
//! 	medium::{conclude, ClassConfidence, ClassSignal},
//! 	DiskType,
//! };
//!
//! let bridge = [ClassSignal::UsbBridge, ClassSignal::Rotational];
//! assert_eq!(conclude(&bridge), (DiskType::Unknown, ClassConfidence::Unknown));
//! ```

use std::fmt;

use serde::{Deserialize, Serialize};
use specta::Type;

use super::types::DiskType;

/// How much the signals support the suggested class.
#[derive(
	Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Type,
)]
pub enum ClassConfidence {
	/// Nothing supports a class. The suggestion is `Unknown`.
	#[default]
	Unknown,
	/// Something between WingDrive and the disk can be the one that answered.
	Low,
	/// The system answered, and nothing confirms that it asked the disk itself.
	Medium,
	/// The disk is connected directly and says what it is.
	High,
}

impl fmt::Display for ClassConfidence {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(match self {
			Self::Unknown => "unknown",
			Self::Low => "low",
			Self::Medium => "medium",
			Self::High => "high",
		})
	}
}

/// One fact behind the suggested class of a volume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum ClassSignal {
	/// Filesystem of the volume. It decides nothing and helps to recognize the disk.
	FileSystem { name: String },
	/// Filesystem served by another computer, which does not say what holds the data.
	NetworkMount { name: String },
	/// Storage soldered into a phone or tablet.
	BuiltInFlash,
	/// Bus on which the disk answers for itself: NVMe, SATA or a card reader.
	Transport { name: String },
	/// Controller, possibly RAID, that answers for the disks behind it.
	Controller { name: String },
	/// USB bridge or stick, which often does not pass on what the disk is.
	UsbBridge,
	/// Disk of a virtual machine, or a file that acts as a disk.
	VirtualDisk { name: String },
	/// Block device served by another computer.
	NetworkDisk { name: String },
	/// The system does not say how the disk is connected.
	UnknownTransport,
	/// The system flags the disk as one without moving parts.
	NonRotational,
	/// The system flags the disk as rotating. Linux also does so when it does not know.
	Rotational,
	/// The disk itself reports that nothing in it rotates.
	SolidState,
	/// The disk itself reports its rotation speed.
	RotationRate { rpm: u16 },
	/// The disk was asked for its rotation speed and did not report one.
	SilentDisk,
	/// The volume spans several disks.
	SpansDisks,
	/// The system reports nothing about the disk.
	NoMetadata,
	/// Median times of the probe that the user asked for, for 4 KiB at scattered positions.
	Probe {
		read_us: u32,
		write_us: u32,
		/// The reads were spread over the files of the whole volume. Otherwise they are from the
		/// few megabytes that the probe had just written, which a disk still has in its memory.
		#[serde(default)]
		spread: bool,
	},
}

impl fmt::Display for ClassSignal {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		match self {
			Self::FileSystem { name } => write!(f, "filesystem: {name}"),
			Self::NetworkMount { name } => {
				write!(
					f,
					"network mount ({name}): the server does not name its disk"
				)
			}
			Self::BuiltInFlash => write!(f, "built-in storage, which is always flash"),
			Self::Transport { name } => write!(f, "connected by {name}"),
			Self::Controller { name } => {
				write!(
					f,
					"connected by {name}: a controller can answer for the disk"
				)
			}
			Self::UsbBridge => write!(f, "connected by USB: the bridge can hide the disk"),
			Self::VirtualDisk { name } => {
				write!(f, "virtual disk ({name}): the real disk is hidden")
			}
			Self::NetworkDisk { name } => {
				write!(
					f,
					"network disk ({name}): the server does not name its disk"
				)
			}
			Self::UnknownTransport => write!(f, "the system does not name the connection"),
			Self::NonRotational => write!(f, "rotational flag: off"),
			Self::Rotational => write!(f, "rotational flag: on"),
			Self::SolidState => write!(f, "the disk reports no moving parts"),
			Self::RotationRate { rpm } => write!(f, "the disk reports {rpm} rpm"),
			Self::SilentDisk => write!(f, "the disk does not report a rotation speed"),
			Self::SpansDisks => write!(f, "the volume spans several disks"),
			Self::NoMetadata => write!(f, "the system reports nothing about the disk"),
			Self::Probe {
				read_us,
				write_us,
				spread,
			} => {
				let place = match spread {
					true => "all over the disk",
					false => "in a new file",
				};
				write!(
					f,
					"measured: {read_us} µs for a random read {place}, {write_us} µs for a flushed write"
				)
			}
		}
	}
}

/// Why detection suggests the class of a volume.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ClassEvidence {
	pub confidence: ClassConfidence,
	pub signals: Vec<ClassSignal>,
}

impl ClassEvidence {
	/// Reads what [`Self::to_stored`] wrote. A signal that a newer version added is not readable
	/// here, and no evidence is better than a part of it.
	pub fn from_stored(stored: Option<&str>) -> Self {
		stored
			.and_then(|json| serde_json::from_str(json).ok())
			.unwrap_or_default()
	}

	/// Value for the library database, where NULL means that no signal was collected.
	pub fn to_stored(&self) -> Option<String> {
		(!self.signals.is_empty())
			.then(|| serde_json::to_string(self).ok())
			.flatten()
	}

	/// The last measurement, if the user ever asked for one.
	pub fn probe(&self) -> Option<&ClassSignal> {
		self.signals
			.iter()
			.find(|signal| matches!(signal, ClassSignal::Probe { .. }))
	}
}

// The limits lie between the disks that were measured on 2026-12-27, as a random read in a new file
// and a flushed write: NVMe 74 and 750 µs, eMMC behind USB 320 and 1000 to 1200 µs, a hard disk
// behind USB 460 to 730 and 9600 µs, SATA hard disks 4800 to 12700 and 49000 to 60000 µs.

/// A head has to move for a random read this slow: half a turn takes 4.2 ms at 7200 rpm.
const SPINNING_READ_US: u32 = 2_500;
/// Reads this fast come from flash, or from the memory that every hard disk has.
const FLASH_READ_US: u32 = 1_000;
/// No flash answers this fast. The file cache of the system did.
const CACHED_READ_US: u32 = 20;
/// Flash finishes a flushed write in this time.
const FLASH_WRITE_US: u32 = 2_000;
/// A hard disk waits for the platter on every flushed write, whatever its memory holds. A turn
/// takes 11.1 ms at 5400 rpm and 8.3 ms at 7200 rpm.
const SPINNING_WRITE_US: u32 = 5_000;

/// What the times of a probe say, and whether they can contradict what the system says.
fn measured_medium(read_us: u32, write_us: u32, spread: bool) -> Option<(DiskType, bool)> {
	let is_fast_read = (CACHED_READ_US..=FLASH_READ_US).contains(&read_us);
	if read_us >= SPINNING_READ_US {
		return Some((DiskType::HDD, true));
	}
	if spread {
		// No disk has files from everywhere in its memory, so only flash answers this fast. Its
		// writes do not matter then: a cheap USB stick needs longer for them than a hard disk.
		return is_fast_read.then_some((DiskType::SSD, true));
	}
	// The memory of the disk answered the reads, so the writes have to tell. Some SSDs are slow
	// to flush too, which is no reason to doubt a disk that says what it is.
	if write_us >= SPINNING_WRITE_US {
		return Some((DiskType::HDD, false));
	}
	(is_fast_read && write_us <= FLASH_WRITE_US).then_some((DiskType::SSD, false))
}

/// The class that the signals suggest, and how much they support it.
///
/// `Unknown` always comes with `ClassConfidence::Unknown`, and only then.
pub fn conclude(signals: &[ClassSignal]) -> (DiskType, ClassConfidence) {
	use ClassConfidence::{High, Low, Medium, Unknown};

	let emulated = signals
		.iter()
		.any(|s| matches!(s, ClassSignal::VirtualDisk { .. }));
	// Behind these the rotational flag is what the kernel says when nobody answers.
	let hidden = emulated || signals.contains(&ClassSignal::UsbBridge);
	let mut ceiling = High;
	let mut found = None;
	let mut measured = None;
	for signal in signals {
		match signal {
			// Neither metadata nor latency says anything about a disk in another computer.
			ClassSignal::NetworkMount { .. } | ClassSignal::NetworkDisk { .. } => {
				return (DiskType::Unknown, Unknown)
			}
			ClassSignal::FileSystem { .. }
			| ClassSignal::Transport { .. }
			| ClassSignal::NoMetadata => {}
			ClassSignal::Controller { .. }
			| ClassSignal::UsbBridge
			| ClassSignal::UnknownTransport => ceiling = ceiling.min(Medium),
			ClassSignal::VirtualDisk { .. } | ClassSignal::SilentDisk | ClassSignal::SpansDisks => {
				ceiling = Low
			}
			ClassSignal::BuiltInFlash | ClassSignal::SolidState => {
				found = Some((DiskType::SSD, High))
			}
			ClassSignal::RotationRate { .. } => found = Some((DiskType::HDD, High)),
			ClassSignal::NonRotational => {
				found.get_or_insert((DiskType::SSD, High));
			}
			ClassSignal::Rotational if hidden => {}
			ClassSignal::Rotational => {
				found.get_or_insert((DiskType::HDD, Medium));
			}
			// The host of a virtual disk or a disk image can answer from its own memory.
			ClassSignal::Probe { .. } if emulated => {}
			ClassSignal::Probe {
				read_us,
				write_us,
				spread,
			} => measured = measured_medium(*read_us, *write_us, *spread),
		}
	}
	match (found, measured) {
		// Slow flash and a busy disk look alike, so a measurement never earns more than low.
		(None, Some((medium, _))) => (medium, Low),
		(None, None) => (DiskType::Unknown, Unknown),
		(Some((medium, _)), Some((other, true))) if medium != other => (medium, Low),
		(Some((medium, confidence)), _) => (medium, confidence.min(ceiling)),
	}
}

#[cfg(test)]
mod tests {
	use super::{ClassConfidence::*, ClassSignal::*, *};

	fn name(name: &str) -> String {
		name.to_string()
	}

	#[test]
	fn a_disk_that_answers_for_itself_gives_a_confident_class() {
		let nvme = Transport { name: name("NVMe") };
		let sata = Transport { name: name("SATA") };
		assert_eq!(conclude(&[nvme, NonRotational]), (DiskType::SSD, High));
		assert_eq!(
			conclude(&[sata.clone(), RotationRate { rpm: 7200 }]),
			(DiskType::HDD, High)
		);
		// The flag alone is also the default of the kernel.
		assert_eq!(
			conclude(&[sata.clone(), Rotational]),
			(DiskType::HDD, Medium)
		);
		assert_eq!(
			conclude(&[sata, Rotational, SilentDisk]),
			(DiskType::HDD, Low)
		);
		assert_eq!(conclude(&[BuiltInFlash]), (DiskType::SSD, High));
	}

	#[test]
	fn whatever_stands_before_the_disk_limits_the_confidence() {
		let raid = Controller { name: name("SCSI") };
		let qemu = VirtualDisk { name: name("QEMU") };
		for (signals, expected) in [
			(vec![UsbBridge, Rotational], (DiskType::Unknown, Unknown)),
			(vec![UsbBridge, NonRotational], (DiskType::SSD, Medium)),
			(
				vec![UsbBridge, RotationRate { rpm: 5400 }],
				(DiskType::HDD, Medium),
			),
			(vec![qemu.clone(), Rotational], (DiskType::Unknown, Unknown)),
			(vec![qemu, SolidState], (DiskType::SSD, Low)),
			(vec![raid, NonRotational], (DiskType::SSD, Medium)),
			(
				vec![UnknownTransport, NonRotational],
				(DiskType::SSD, Medium),
			),
			(
				vec![UnknownTransport, NonRotational, SpansDisks],
				(DiskType::SSD, Low),
			),
			(vec![NoMetadata], (DiskType::Unknown, Unknown)),
			(vec![], (DiskType::Unknown, Unknown)),
		] {
			assert_eq!(conclude(&signals), expected, "{signals:?}");
		}
	}

	#[test]
	fn a_disk_in_another_computer_stays_unknown_whatever_was_measured() {
		let fast = Probe {
			read_us: 200,
			write_us: 300,
			spread: true,
		};
		for remote in [
			NetworkMount { name: name("nfs4") },
			NetworkDisk {
				name: name("iSCSI"),
			},
		] {
			assert_eq!(
				conclude(&[remote, NonRotational, fast.clone()]),
				(DiskType::Unknown, Unknown)
			);
		}
	}

	#[test]
	fn a_measurement_fills_a_gap_but_never_earns_confidence() {
		let probe = |read_us, write_us| Probe {
			read_us,
			write_us,
			spread: false,
		};
		let bridge = |probe| conclude(&[UsbBridge, Rotational, probe]);
		assert_eq!(bridge(probe(9_000, 12_000)), (DiskType::HDD, Low));
		assert_eq!(bridge(probe(200, 400)), (DiskType::SSD, Low));
		// The memory of a hard disk answers fast too, but the flushed write gives it away.
		assert_eq!(bridge(probe(200, 11_000)), (DiskType::HDD, Low));
		assert_eq!(bridge(probe(200, 3_000)), (DiskType::Unknown, Unknown));
		assert_eq!(bridge(probe(1_800, 400)), (DiskType::Unknown, Unknown));
		assert_eq!(bridge(probe(4, 138)), (DiskType::Unknown, Unknown));

		let nvme = Transport { name: name("NVMe") };
		let known = |probe| conclude(&[nvme.clone(), NonRotational, probe]);
		assert_eq!(known(probe(100, 100)), (DiskType::SSD, High));
		assert_eq!(known(probe(1_800, 100)), (DiskType::SSD, High));
		// Regression: a disk image became an SSD, because the file cache behind it answered.
		let image = VirtualDisk { name: name("loop") };
		for measured in [probe(30, 199), probe(9_000, 12_000)] {
			assert_eq!(
				conclude(&[image.clone(), Rotational, measured]),
				(DiskType::Unknown, Unknown)
			);
		}
		// It can weaken what the system says, not replace it.
		assert_eq!(known(probe(9_000, 100)), (DiskType::SSD, Low));
		// An SSD without a capacitor is slow to flush, and it is still an SSD.
		assert_eq!(known(probe(100, 9_600)), (DiskType::SSD, High));
	}

	/// The disks of the table in VOL-008, with their medians. The reads of all of them came from
	/// the file that the test had just written.
	#[test]
	fn the_measured_disks_get_their_class_from_the_times_alone() {
		for (disk, read_us, write_us, expected) in [
			("NVMe, internal", 74, 750, DiskType::SSD),
			("SATA hard disk, fastest", 4_800, 49_000, DiskType::HDD),
			("SATA hard disk, slowest", 12_700, 60_000, DiskType::HDD),
			// Regression: this one stayed unknown.
			("Seagate BUP Slim, USB", 460, 9_600, DiskType::HDD),
			("Seagate BUP Slim, USB", 730, 9_600, DiskType::HDD),
			("Phone as a USB disk, eMMC", 320, 1_000, DiskType::SSD),
			("Phone as a USB disk, eMMC", 320, 1_200, DiskType::SSD),
		] {
			let probe = Probe {
				read_us,
				write_us,
				spread: false,
			};
			let found = conclude(&[UsbBridge, Rotational, probe]);
			assert_eq!(found, (expected, Low), "{disk}: {read_us} / {write_us}");
		}
	}

	#[test]
	fn reads_from_all_over_the_disk_decide_alone() {
		let bridge = |read_us, write_us| {
			let probe = Probe {
				read_us,
				write_us,
				spread: true,
			};
			conclude(&[UsbBridge, Rotational, probe])
		};
		assert_eq!(bridge(14_000, 9_600), (DiskType::HDD, Low));
		// A bridge that does not wait for the platter, which looked like flash.
		assert_eq!(bridge(14_000, 400), (DiskType::HDD, Low));
		// A cheap stick, which writes more slowly than a hard disk.
		assert_eq!(bridge(600, 45_000), (DiskType::SSD, Low));
		assert_eq!(bridge(1_800, 9_600), (DiskType::Unknown, Unknown));
		assert_eq!(bridge(4, 9_600), (DiskType::Unknown, Unknown), "file cache");
		let probe = Probe {
			read_us: 14_000,
			write_us: 100,
			spread: true,
		};
		assert_eq!(
			conclude(&[NonRotational, probe]),
			(DiskType::SSD, Low),
			"it contradicts the system"
		);
	}

	#[test]
	fn a_probe_of_an_older_version_had_its_reads_in_a_new_file() {
		let stored =
			r#"{"confidence":"Low","signals":[{"type":"Probe","read_us":320,"write_us":1000}]}"#;
		assert_eq!(
			ClassEvidence::from_stored(Some(stored)).probe(),
			Some(&Probe {
				read_us: 320,
				write_us: 1_000,
				spread: false
			})
		);
	}

	#[test]
	fn evidence_survives_the_database_and_unreadable_evidence_is_none() {
		let evidence = ClassEvidence {
			confidence: Low,
			signals: vec![
				FileSystem {
					name: name("exFAT"),
				},
				UsbBridge,
				Probe {
					read_us: 9_000,
					write_us: 1,
					spread: true,
				},
			],
		};
		let stored = evidence.to_stored().unwrap();
		assert_eq!(ClassEvidence::from_stored(Some(&stored)), evidence);
		assert!(evidence.probe().is_some());
		assert_eq!(ClassEvidence::default().to_stored(), None);
		for unreadable in [
			None,
			Some(""),
			Some(r#"{"confidence":"High","signals":[{"type":"Telepathy"}]}"#),
		] {
			assert_eq!(
				ClassEvidence::from_stored(unreadable),
				ClassEvidence::default()
			);
		}
	}

	#[test]
	fn every_signal_reads_as_a_sentence_of_its_own() {
		let named: [fn(String) -> ClassSignal; 6] = [
			|name| FileSystem { name },
			|name| NetworkMount { name },
			|name| Transport { name },
			|name| Controller { name },
			|name| VirtualDisk { name },
			|name| NetworkDisk { name },
		];
		let mut texts: Vec<String> = named
			.iter()
			.map(|signal| signal(name("xyz")).to_string())
			.collect();
		assert!(texts.iter().all(|text| text.contains("xyz")), "{texts:?}");
		texts.extend(
			[
				BuiltInFlash,
				UsbBridge,
				UnknownTransport,
				NonRotational,
				Rotational,
				SolidState,
				SilentDisk,
				SpansDisks,
				NoMetadata,
				RotationRate { rpm: 5400 },
				Probe {
					read_us: 1,
					write_us: 2,
					spread: false,
				},
				Probe {
					read_us: 1,
					write_us: 2,
					spread: true,
				},
			]
			.iter()
			.map(ToString::to_string),
		);
		let count = texts.len();
		texts.sort();
		texts.dedup();
		assert_eq!(texts.len(), count);
		assert_eq!(
			[Unknown, Low, Medium, High].map(|c| c.to_string()),
			["unknown", "low", "medium", "high"]
		);
	}
}
