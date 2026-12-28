//! # Names of physical disks
//!
//! Redundancy counts copies by physical disk, so every system has to give one disk the same name.
//! Each one describes a disk in its own way. The readers in `platform` copy what the system says
//! into [`DiskAnswers`], and [`identity`] alone decides what the disk is called. It needs no disk,
//! so its tests run everywhere with recorded answers.
//!
//! ## What leaves the computer
//!
//! Peers and backups of a library read the name, and a serial number identifies the owner of a
//! disk. The name is therefore a digest: Argon2id over the answer of the disk, with a fixed public
//! salt. There is no secret key, and that is on purpose. A disk that moves to another computer has
//! to get the same name there, also when the two never talked to each other, so the only input can
//! be what the disk itself says. A key of the library would not help either, because everyone who
//! can read the name has the library.
//!
//! Serial numbers are short and follow a pattern, so a fast hash could be turned back by trying all
//! of them. Argon2id makes each try cost [`MEMORY_KIB`] of memory and about 50 ms on a server
//! processor of 2026. The 2^36 numbers that one maker can put into a world wide name take a century
//! of that. This is a cost and not a proof. Six unknown digits take half a day, and someone who
//! already knows a serial number can check whether a library has that disk.
//!
//! ## Several names for one disk
//!
//! Not every system can read every answer. macOS does not show the world wide name of a SATA disk,
//! and Linux does not ask for it behind most USB bridges. A disk therefore keeps each name that the
//! system could read, and two disks are compared by the strongest name that both have. An
//! enclosure that takes one disk after another shows why the order matters: its USB serial number
//! is the same for all of them, and the world wide names behind it are not.
//!
//! ## Example
//! ```rust
//! use wing_core::volume::physical_disk::{identity, share_a_disk, DiskAnswers};
//!
//! let answers = |serial: &str| DiskAnswers {
//! 	serial: Some(serial.into()),
//! 	..Default::default()
//! };
//! let one = identity(&[answers("S4X1NX0M")]).unwrap();
//! // Another system, with other padding and case.
//! let again = identity(&[answers(" s4x1nx0m ")]).unwrap();
//! let other = identity(&[answers("S4X1NX0N")]).unwrap();
//! assert!(!one.contains("S4X1"));
//! assert_eq!(share_a_disk(&one, &again), Some(true));
//! assert_eq!(share_a_disk(&one, &other), Some(false));
//! ```

use std::{
	collections::HashMap,
	sync::{LazyLock, Mutex},
};

/// Start of a name in the present form. A value without it is not comparable with one that has it.
const VERSION: &str = "v2:";
/// Start of a name that 3.20.0 or older wrote, after [`retire`] protected it.
const RETIRED: &str = "v1:";
/// Public on purpose, see the module documentation. Another value would rename every disk.
const SALT: &[u8] = b"wingdrive physical disk v2";
/// Memory of one Argon2id computation.
pub const MEMORY_KIB: u32 = 32 * 1024;
const PASSES: u32 = 2;

/// What a system says about one whole disk, copied without judging it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiskAnswers {
	/// The disk is emulated, or another computer serves it. Two of them can be files on one real
	/// disk, so it never gets a name.
	pub hidden: bool,
	/// Vendor and model, in which the disk of a virtual machine usually gives itself away.
	pub model: String,
	/// World wide name of a SATA or SAS disk as `naa.<hex>`, or of an NVMe namespace as
	/// `eui.<hex>`.
	pub wwn: Option<String>,
	/// Serial number that the disk reports over NVMe, SATA or SAS.
	pub serial: Option<String>,
	/// CID register of an SD card or eMMC.
	pub card: Option<String>,
	/// The USB device that the disk is behind, if there is one.
	pub usb: Option<UsbAnswers>,
}

/// How a USB device describes itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UsbAnswers {
	pub vendor: u16,
	pub product: u16,
	pub serial: Option<String>,
}

impl DiskAnswers {
	/// The names of this disk, the strongest first. Each starts with the letter of its kind.
	fn names(&self) -> Vec<String> {
		if self.hidden || is_emulated(&self.model) {
			return Vec::new();
		}
		if let Some(card) = self.card.as_deref().and_then(usable) {
			return vec![format!("c{card}")];
		}
		let wwn = self.wwn.as_deref().and_then(world_wide_name);
		let serial = match &self.usb {
			// What comes through a bridge can be the serial number of the bridge.
			Some(_) => None,
			None => self.serial.as_deref().and_then(usable),
		};
		let bridge = self.usb.as_ref().and_then(|usb| {
			let serial = usable(usb.serial.as_deref()?)?;
			Some(format!("u{:04x}:{:04x}:{serial}", usb.vendor, usb.product))
		});
		let is_namespace = wwn.as_ref().is_some_and(|name| name.starts_with('e'));
		let (disk, namespace) = match is_namespace {
			true => (None, wwn),
			false => (wwn, None),
		};
		// The namespaces of one NVMe drive share its serial number, so that comes first.
		disk.into_iter()
			.chain(serial.map(|serial| format!("s{serial}")))
			.chain(namespace)
			.chain(bridge)
			.collect()
	}
}

/// Whether a hypervisor or a disk image made this disk, going by its vendor and model.
pub fn is_emulated(model: &str) -> bool {
	let model = model.to_uppercase();
	["QEMU", "VBOX", "VMWARE", "VIRTUAL", "VIRTIO"]
		.iter()
		.any(|name| model.contains(name))
}

/// The letters and digits of a serial number, or `None` when it names no single device.
///
/// Systems pad, quote and capitalize it in different ways. Cheap bridges all carry the same
/// placeholder, which would turn every disk behind them into one.
fn usable(serial: &str) -> Option<String> {
	let serial: String = serial
		.chars()
		.filter(char::is_ascii_alphanumeric)
		.map(|c| c.to_ascii_uppercase())
		.collect();
	let is_repeated = serial
		.chars()
		.zip(serial.chars().skip(1))
		.all(|(one, next)| one == next);
	let is_counted = [
		"0123456789ABCDEF",
		"123456789ABCDEF",
		"01234567890123456789",
		"12345678901234567890",
	]
	.iter()
	.any(|digits| digits.starts_with(&serial) || serial.starts_with(digits));
	(serial.len() >= 4 && !is_repeated && !is_counted).then_some(serial)
}

/// A world wide name with the letter of its kind, or `None` when nobody guarantees that it is
/// unique.
fn world_wide_name(text: &str) -> Option<String> {
	let (format, digits) = text.trim().split_once('.')?;
	let digits = digits.to_ascii_lowercase();
	let is_hex = digits.len() >= 16 && digits.chars().all(|c| c.is_ascii_hexdigit());
	let is_empty = |digits: &str| digits.bytes().all(|digit| digit == b'0');
	if !is_hex || is_empty(&digits[1..]) {
		return None;
	}
	match format {
		// IEEE assigns 2, 5 and 6, with the number of a maker behind the first digit. A driver makes
		// up 3 for a disk without a name, and some bridges leave the maker empty.
		"naa" if digits.starts_with(['2', '5', '6']) && !is_empty(&digits[1..7]) => {
			Some(format!("w{digits}"))
		}
		"eui" => Some(format!("e{digits}")),
		_ => None,
	}
}

/// Name of the disks that hold a volume, or `None` when one of them cannot be named.
///
/// The value is `v2:` and the disks, separated by `+`. Each disk is a list of names separated by
/// `.`, and each name is the letter of its kind and a digest of 128 bits. A volume on several disks
/// lists all of them, because it is lost with any one. Compare two values with [`share_a_disk`] and
/// not as text: two systems can know different names of one disk.
pub fn identity(disks: &[DiskAnswers]) -> Option<String> {
	let mut named = Vec::with_capacity(disks.len());
	for disk in disks {
		let names: Vec<String> = disk.names().iter().map(|name| protect(name)).collect();
		if names.is_empty() {
			return None;
		}
		named.push(names.join("."));
	}
	// Systems list the disks of an array in any order, and a disk with two paths twice.
	named.sort();
	named.dedup();
	(!named.is_empty()).then(|| format!("{VERSION}{}", named.join("+")))
}

/// The kind of a name and its digest.
fn protect(name: &str) -> String {
	let kind = name.chars().next().unwrap_or('?');
	format!("{kind}{}", digest(name))
}

/// The digest of a text. It is slow on purpose, so the results are kept while the process runs:
/// detection asks for the same disks every few seconds.
fn digest(text: &str) -> String {
	static KNOWN: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);

	if let Some(known) = KNOWN.lock().ok().and_then(|map| map.get(text).cloned()) {
		return known;
	}
	let digest = compute(text);
	if let Ok(mut map) = KNOWN.lock() {
		map.insert(text.to_string(), digest.clone());
	}
	digest
}

fn compute(text: &str) -> String {
	let params = argon2::Params::new(MEMORY_KIB, PASSES, 1, Some(16)).expect("valid costs");
	let argon = argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params);
	let mut out = [0_u8; 16];
	argon
		.hash_password_into(text.as_bytes(), SALT, &mut out)
		.expect("the salt and the output have valid lengths");
	hex::encode(out)
}

/// Start of a stored value that a person can compare: eight digits for each disk.
pub fn short(stored: &str) -> String {
	let Some(disks) = disks(stored) else {
		return stored.chars().take(8).collect();
	};
	disks
		.iter()
		.filter_map(|names| names.first())
		.map(|(_, digest)| digest.chars().take(8).collect::<String>())
		.collect::<Vec<_>>()
		.join("+")
}

/// Whether two stored values name a common disk, or `None` when one of them is unknown.
///
/// Values of 3.20.0 and older are unknown here. They cover fewer answers, so the same disk would
/// look like two.
pub fn share_a_disk(one: &str, other: &str) -> Option<bool> {
	let (one, other) = (disks(one)?, disks(other)?);
	let is_shared = one
		.iter()
		.any(|disk| other.iter().any(|candidate| is_same(disk, candidate)));
	Some(is_shared)
}

type Names<'a> = Vec<(&'a str, &'a str)>;

fn disks(stored: &str) -> Option<Vec<Names<'_>>> {
	let disks = stored.strip_prefix(VERSION)?.split('+');
	disks
		.map(|names| names.split('.').map(|name| name.split_at_checked(1)))
		.map(Iterator::collect)
		.collect()
}

fn is_same(one: &Names, other: &Names) -> bool {
	one.iter()
		.find_map(|(kind, name)| {
			let (_, same_kind) = other.iter().find(|(candidate, _)| candidate == kind)?;
			Some(name == same_kind)
		})
		.unwrap_or(false)
}

/// Numbers the physical disks behind a list of stored values. `None` stays unknown.
///
/// Values that share a disk get the same number, also through a third one: with A on disk 1, B on
/// disk 2 and C on both, all three count as one place. That can hide a copy that is safe, and never
/// promises one that is not.
pub fn number_disks(stored: &[Option<&str>]) -> Vec<Option<usize>> {
	let mut numbers: Vec<Option<usize>> = Vec::with_capacity(stored.len());
	for (position, value) in stored.iter().enumerate() {
		let Some(value) = value.filter(|value| disks(value).is_some()) else {
			numbers.push(None);
			continue;
		};
		let mut number = position;
		for earlier in 0..position {
			let is_shared = stored[earlier].and_then(|other| share_a_disk(value, other));
			let (Some(true), Some(found)) = (is_shared, numbers[earlier]) else {
				continue;
			};
			let (keep, replace) = (number.min(found), number.max(found));
			for known in numbers.iter_mut().filter(|known| **known == Some(replace)) {
				*known = Some(keep);
			}
			number = keep;
		}
		numbers.push(Some(number));
	}
	numbers
}

/// Protects a value of 3.20.0 or older, which was a fast hash of the serial number.
///
/// The result says nothing about redundancy anymore. It is kept because it can still prove that a
/// volume of an older library is on the disk that is mounted now, see
/// [`Volume::former_disk`](crate::domain::Volume).
pub fn retire(stored: &str) -> Option<String> {
	let is_fast_hash = stored.len() == 32
		&& stored
			.bytes()
			.all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
	is_fast_hash.then(|| format!("{RETIRED}{}", digest(stored)))
}

/// Whether a stored value is a retired one.
pub fn is_retired(stored: &str) -> bool {
	stored.starts_with(RETIRED)
}

/// Accepts a value that another device sent, if this version can compare it.
///
/// A peer with 3.20.0 sends the fast hash. It must not reach this library, and it could not be
/// compared here anyway, so its disk is unknown until the peer updates.
pub fn received(stored: &str) -> Option<&str> {
	disks(stored).map(|_| stored)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn direct(serial: &str) -> DiskAnswers {
		DiskAnswers {
			serial: Some(serial.into()),
			..Default::default()
		}
	}

	fn usb(serial: &str, wwn: Option<&str>) -> DiskAnswers {
		DiskAnswers {
			wwn: wwn.map(Into::into),
			usb: Some(UsbAnswers {
				vendor: 0x0bc2,
				product: 0xab24,
				serial: Some(serial.into()),
			}),
			..Default::default()
		}
	}

	fn compare(one: &DiskAnswers, other: &DiskAnswers) -> Option<bool> {
		share_a_disk(
			&identity(std::slice::from_ref(one))?,
			&identity(std::slice::from_ref(other))?,
		)
	}

	#[test]
	fn a_disk_has_one_identity_whatever_a_system_can_read() {
		// The same SATA disk: Linux and Windows read both answers, macOS only the serial number.
		let full = DiskAnswers {
			wwn: Some("naa.5000C500A1B2C3D4".into()),
			serial: Some("            WL1234AB".into()),
			..Default::default()
		};
		assert_eq!(compare(&full, &direct("WL1234AB")), Some(true));
		assert_eq!(compare(&full, &direct("WL1234AC")), Some(false));

		// The same USB disk: a bridge that passes the name on, and a system that did not ask.
		let bridge = usb("NA9ABCDE", Some("naa.5000c500a1b2c3d4"));
		assert_eq!(compare(&bridge, &usb("na9abcde", None)), Some(true));
		let mut other_product = usb("NA9ABCDE", None);
		other_product.usb.as_mut().unwrap().product = 1;
		assert_eq!(compare(&bridge, &other_product), Some(false));
	}

	#[test]
	fn two_disks_in_one_enclosure_are_two_when_it_passes_their_names_on() {
		let slot = |wwn| usb("DOCK0042", wwn);
		let (one, two) = (
			slot(Some("naa.5000c500a1b2c3d4")),
			slot(Some("naa.50014ee2b1c2d3e4")),
		);
		assert_eq!(compare(&one, &two), Some(false));
		// Without the names there is one enclosure. That raises an alarm and hides none.
		assert_eq!(compare(&slot(None), &slot(None)), Some(true));
	}

	#[test]
	fn an_answer_that_names_no_single_disk_is_not_used() {
		for serial in [
			"",
			"   ",
			"00000000",
			"0123456789ABCDEF",
			"123456789012",
			"0123456789AB",
			"abc",
			"FFFFFFFFFFFF",
		] {
			assert_eq!(identity(&[direct(serial)]), None, "{serial:?}");
			assert_eq!(identity(&[usb(serial, None)]), None, "{serial:?}");
		}
		for wwn in [
			// Made up by a driver, for a disk without a name.
			"naa.3333333000000fa0",
			"naa.5000000000000000",
			"naa.5000000000000001",
			"naa.0000000000000000",
			"naa.50",
			"t10.ATA     QEMU HARDDISK   QM00001",
			"5000c500a1b2c3d4",
			"",
		] {
			let disk = DiskAnswers {
				wwn: Some(wwn.into()),
				..Default::default()
			};
			assert_eq!(identity(&[disk]), None, "{wwn:?}");
		}
	}

	#[test]
	fn a_disk_that_can_be_a_file_on_another_one_has_no_identity() {
		let hidden = DiskAnswers {
			hidden: true,
			..direct("S4X1NX0M")
		};
		assert_eq!(identity(&[hidden]), None);
		for model in [
			"QEMU HARDDISK",
			"ATA VBOX HARDDISK",
			"VMware Virtual NVMe Disk",
			"Msft Virtual Disk",
			"Apple Inc. VirtIO Block Media",
		] {
			let disk = DiskAnswers {
				model: model.into(),
				..direct("S4X1NX0M")
			};
			assert_eq!(identity(&[disk]), None, "{model}");
		}
	}

	#[test]
	fn the_namespaces_of_one_nvme_drive_are_one_disk() {
		let namespace = |eui: &str, serial: Option<&str>| DiskAnswers {
			wwn: Some(format!("eui.{eui}")),
			serial: serial.map(Into::into),
			..Default::default()
		};
		let drive = Some("S4X1NX0M");
		let (one, two) = ("0025385201b42f5c", "0025385201b42f5d");
		assert_eq!(
			compare(&namespace(one, drive), &namespace(two, drive)),
			Some(true)
		);
		assert_eq!(
			compare(&namespace(one, drive), &namespace(one, None)),
			Some(true),
			"a system where the drive itself does not answer"
		);
		assert_eq!(
			compare(&namespace(one, None), &namespace(one, None)),
			Some(true)
		);
		assert_eq!(
			compare(&namespace(one, None), &namespace(two, None)),
			Some(false)
		);
	}

	#[test]
	fn a_card_is_named_by_its_register_and_not_by_its_reader() {
		let card = |cid: &str| DiskAnswers {
			card: Some(cid.into()),
			serial: Some("0x12345678".into()),
			..Default::default()
		};
		assert_eq!(
			compare(&card("03534453aa11"), &card("03534453AA11")),
			Some(true)
		);
		assert_eq!(
			compare(&card("03534453aa11"), &card("03534453aa12")),
			Some(false)
		);
	}

	#[test]
	fn a_volume_on_several_disks_has_all_of_them() {
		let (a, b, c) = (direct("DISK-A01"), direct("DISK-B02"), direct("DISK-C03"));
		let both = identity(&[a.clone(), b.clone()]).unwrap();
		assert_eq!(both, identity(&[b.clone(), a.clone(), a.clone()]).unwrap());
		for (disk, is_shared) in [(&a, true), (&b, true), (&c, false)] {
			let alone = identity(std::slice::from_ref(disk)).unwrap();
			assert_eq!(share_a_disk(&both, &alone), Some(is_shared));
		}
		// One unknown disk could be any other, so the volume proves nothing.
		assert_eq!(identity(&[a, DiskAnswers::default()]), None);
		assert_eq!(identity(&[]), None);
	}

	#[test]
	fn a_person_sees_the_start_of_each_digest() {
		let one = identity(&[direct("DISK-A01")]).unwrap();
		assert_eq!(short(&one), one["v2:s".len()..][..8]);
		let both = identity(&[direct("DISK-A01"), direct("DISK-B02")]).unwrap();
		assert_eq!(short(&both).len(), 8 + "+".len() + 8);
		assert_eq!(short("0123456789abcdef"), "01234567");
	}

	#[test]
	fn volumes_are_numbered_by_the_disks_that_they_share() {
		let name = |disks: &[&str]| {
			identity(&disks.iter().map(|disk| direct(disk)).collect::<Vec<_>>()).unwrap()
		};
		let (a, b, c) = (
			name(&["DISK-A01"]),
			name(&["DISK-B02"]),
			name(&["DISK-C03"]),
		);
		let both = name(&["DISK-A01", "DISK-B02"]);
		let number = |values: &[&str]| {
			number_disks(&values.iter().map(|value| Some(*value)).collect::<Vec<_>>())
		};
		assert_eq!(number(&[&a, &b, &a]), [Some(0), Some(1), Some(0)]);
		// The volume on both disks joins the two.
		assert_eq!(
			number(&[&c, &a, &b, &both]),
			[Some(0), Some(1), Some(1), Some(1)]
		);
		assert_eq!(number(&[&both, &a, &b]), [Some(0), Some(0), Some(0)]);
		let old = "0123456789abcdef0123456789abcdef";
		assert_eq!(
			number_disks(&[None, Some(&a), Some(old), Some(&a)]),
			[None, Some(1), None, Some(1)]
		);
	}

	#[test]
	fn the_stored_value_hides_the_serial_number_and_costs_time_to_guess() {
		let disk = DiskAnswers {
			wwn: Some("naa.5000c500a1b2c3d4".into()),
			..direct("WL1234AB")
		};
		let stored = identity(&[disk]).unwrap();
		assert!(stored.starts_with("v2:w"));
		assert_eq!(stored.len(), "v2:".len() + 33 + ".".len() + 33);
		let lower = stored.to_lowercase();
		assert!(!lower.contains("5000c500") && !lower.contains("wl1234"));
		// The value must not change: it would turn every disk of a library into another one.
		assert_eq!(
			identity(&[direct("WL1234AB")]).unwrap(),
			format!("v2:s{}", digest("sWL1234AB"))
		);
		// Not a hash that a graphics card computes a billion times a second.
		assert!(
			MEMORY_KIB * PASSES >= 2 * 19 * 1024,
			"OWASP asks for 19 MiB"
		);
	}

	#[test]
	fn a_value_of_an_older_version_is_protected_and_proves_nothing() {
		let old = "0123456789abcdef0123456789abcdef";
		let retired = retire(old).unwrap();
		assert!(is_retired(&retired) && !retired.contains(old));
		assert_eq!(retire(old).unwrap(), retired, "two devices still agree");
		let new = identity(&[direct("WL1234AB")]).unwrap();
		for value in [&retired, &new, "disk-a", ""] {
			assert_eq!(retire(value), None, "{value}");
		}
		for unknown in [old, &retired, "v3:s00", "", "disk-a", "v2:"] {
			assert_eq!(share_a_disk(unknown, &new), None, "{unknown}");
			assert_eq!(received(unknown), None, "{unknown}");
		}
		assert_eq!(received(&new), Some(new.as_str()));
	}
}
