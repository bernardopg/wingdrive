//! # Physical disks on macOS
//!
//! `df` and `diskutil` name a disk by the order in which it appeared, and an APFS volume sits on a
//! synthesized disk that macOS makes up from a partition elsewhere. The I/O registry knows the
//! hardware: every partition hangs below the device that holds it. `ioreg -a` prints that tree as a
//! property list, in the same words for every language of the system.
//!
//! Reading the registry needs a Mac. Everything after that works on the text of the two calls, so
//! the tests run on every system.

use std::io::Cursor;

use plist::{Dictionary, Value};

use crate::volume::physical_disk::{self, DiskAnswers, UsbAnswers};

/// Where the registry keeps the nodes below a node.
const CHILDREN: &str = "IORegistryEntryChildren";

/// The parts of the I/O registry that describe disks.
#[derive(Debug, Default)]
pub struct Registry {
	/// Trees of the block storage devices, down to their partitions and APFS volumes.
	storage: Vec<Value>,
	/// Trees of the USB devices, which hold the same block storage devices.
	usb: Vec<Value>,
}

impl Registry {
	/// Asks the system. A call that fails leaves its part empty, and the disks unknown.
	#[cfg(target_os = "macos")]
	pub fn read() -> Self {
		let class = |name| {
			std::process::Command::new("ioreg")
				.args(["-a", "-r", "-l", "-c", name])
				.output()
				.map(|output| output.stdout)
				.unwrap_or_default()
		};
		Self::recorded(&class("IOBlockStorageDevice"), &class("IOUSBHostDevice"))
	}

	/// The registry in the output of `ioreg -a -r -l -c` for `IOBlockStorageDevice` and for
	/// `IOUSBHostDevice`.
	pub fn recorded(storage: &[u8], usb: &[u8]) -> Self {
		// The output is empty when no device has the class.
		let trees = |text: &[u8]| match Value::from_reader_xml(Cursor::new(text)) {
			Ok(Value::Array(trees)) => trees,
			_ => Vec::new(),
		};
		Self {
			storage: trees(storage),
			usb: trees(usb),
		}
	}

	/// Name of the disks that hold these partitions, such as the physical stores of an APFS
	/// container. A Fusion drive has two.
	pub fn physical_disk(&self, partitions: &[impl AsRef<str>]) -> Option<String> {
		let mut disks = Vec::new();
		for partition in partitions {
			let partition = partition.as_ref();
			let found = self.disks_of(partition);
			if found.is_empty() {
				return None;
			}
			disks.extend(found);
		}
		physical_disk::identity(&disks)
	}

	/// What each device below which the partition hangs says about itself.
	fn disks_of(&self, partition: &str) -> Vec<DiskAnswers> {
		let holders = self
			.storage
			.iter()
			.filter_map(Value::as_dictionary)
			.filter(|device| holds(device, partition));
		holders
			.map(|device| self.answers(device, partition))
			.collect()
	}

	fn answers(&self, device: &Dictionary, partition: &str) -> DiskAnswers {
		let part = |name: &str| device.get(name).and_then(Value::as_dictionary);
		let characteristic = |name: &str| text(part("Device Characteristics")?.get(name)?);
		let protocol = |name: &str| text(part("Protocol Characteristics")?.get(name)?);

		let interconnect = protocol("Physical Interconnect").unwrap_or_default();
		let location = protocol("Physical Interconnect Location").unwrap_or_default();
		let is_usb = interconnect == "USB";
		let usb = self
			.usb
			.iter()
			.filter_map(Value::as_dictionary)
			.find_map(|root| usb_device(root, partition));
		DiskAnswers {
			// A disk image is a file on another disk.
			hidden: interconnect == "Virtual Interface" || location == "File",
			model: ["Vendor Name", "Product Name"]
				.iter()
				.filter_map(|name| characteristic(name))
				.collect::<Vec<_>>()
				.join(" "),
			wwn: None,
			serial: characteristic("Serial Number"),
			card: None,
			// Without its USB device, the serial number of the disk could be the one of a bridge.
			usb: usb.or_else(|| is_usb.then(UsbAnswers::default)),
		}
	}
}

/// The USB device closest to the partition. The hubs above it hold it too.
fn usb_device(node: &Dictionary, partition: &str) -> Option<UsbAnswers> {
	if !holds(node, partition) {
		return None;
	}
	if let Some(closer) = children(node).find_map(|child| usb_device(child, partition)) {
		return Some(closer);
	}
	let number = |name: &str| {
		let number = node.get(name)?.as_unsigned_integer()?;
		u16::try_from(number).ok()
	};
	Some(UsbAnswers {
		vendor: number("idVendor")?,
		product: number("idProduct")?,
		serial: ["USB Serial Number", "kUSBSerialNumberString"]
			.iter()
			.find_map(|name| text(node.get(name)?)),
	})
}

/// Whether a disk or partition with this BSD name hangs below a node.
fn holds(node: &Dictionary, name: &str) -> bool {
	node.get("BSD Name").and_then(Value::as_string) == Some(name)
		|| children(node).any(|child| holds(child, name))
}

fn children(node: &Dictionary) -> impl Iterator<Item = &Dictionary> {
	node.get(CHILDREN)
		.and_then(Value::as_array)
		.into_iter()
		.flatten()
		.filter_map(Value::as_dictionary)
}

fn text(value: &Value) -> Option<String> {
	let text = value.as_string()?.trim();
	(!text.is_empty()).then(|| text.to_string())
}

/// The partitions below a volume, from the text of `diskutil info`: the physical stores of an APFS
/// volume, or the volume itself.
pub fn stores_of(info: &str) -> Vec<String> {
	let field = |name: &str| {
		info.lines()
			.filter_map(|line| line.trim().strip_prefix(name))
			.map(|value| value.trim().to_string())
			.collect::<Vec<_>>()
	};
	match field("APFS Physical Store:") {
		stores if stores.is_empty() => field("Device Identifier:"),
		stores => stores,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// A node with a class, properties and children, as `ioreg -a` prints it.
	fn node(class: &str, properties: &str, children: &[String]) -> String {
		let children = match children.is_empty() {
			true => String::new(),
			false => format!("<key>{CHILDREN}</key><array>{}</array>", children.concat()),
		};
		format!(
			"<dict><key>IOObjectClass</key><string>{class}</string>{properties}{children}</dict>"
		)
	}

	fn trees(nodes: &[String]) -> Vec<u8> {
		format!(
			"<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<plist version=\"1.0\"><array>{}</array></plist>\n",
			nodes.concat()
		)
		.into_bytes()
	}

	fn media(name: &str, children: &[String]) -> String {
		let name = format!("<key>BSD Name</key><string>{name}</string>");
		node("IOMedia", &name, children)
	}

	fn storage(product: &str, serial: Option<&str>, bus: (&str, &str), disk: String) -> String {
		let serial = serial.map_or(String::new(), |serial| {
			format!("<key>Serial Number</key><string>{serial}</string>")
		});
		let properties = format!(
			"<key>Device Characteristics</key><dict><key>Product Name</key><string>{product}</string>{serial}</dict>\
			 <key>Protocol Characteristics</key><dict><key>Physical Interconnect</key><string>{}</string>\
			 <key>Physical Interconnect Location</key><string>{}</string></dict>",
			bus.0, bus.1
		);
		node("IOBlockStorageDevice", &properties, &[disk])
	}

	fn usb(vendor: u16, product: u16, serial: Option<&str>, below: &[String]) -> String {
		let serial = serial.map_or(String::new(), |serial| {
			format!("<key>USB Serial Number</key><string>{serial}</string>")
		});
		let properties = format!(
			"<key>idVendor</key><integer>{vendor}</integer><key>idProduct</key><integer>{product}</integer>{serial}"
		);
		node("IOUSBHostDevice", &properties, below)
	}

	/// The internal disk of a Mac with its APFS volumes, a USB disk behind a hub, and a disk image.
	fn registry() -> Registry {
		// The synthesized disk hangs below the partition that is its physical store.
		let container = media("disk3", &[media("disk3s1", &[]), media("disk3s5", &[])]);
		let internal = storage(
			"APPLE SSD AP0512Q",
			Some("0ba01234c5678d90"),
			("Apple Fabric", "Internal"),
			media(
				"disk0",
				&[media("disk0s1", &[]), media("disk0s2", &[container])],
			),
		);
		let backup = media(
			"disk4",
			&[
				media("disk4s1", &[]),
				media("disk4s2", &[media("disk5", &[media("disk5s1", &[])])]),
			],
		);
		let backup = storage("BUP Slim BK", None, ("USB", "External"), backup);
		let image = storage(
			"Disk Image",
			None,
			("Virtual Interface", "File"),
			media("disk6", &[media("disk6s1", &[])]),
		);
		let hub = usb(
			0x05e3,
			0x0610,
			Some("HUB00042"),
			&[usb(0x0bc2, 0xab24, Some("NA9ABCDE"), &[backup.clone()])],
		);
		Registry::recorded(&trees(&[internal, backup, image]), &trees(&[hub]))
	}

	#[test]
	fn the_volumes_of_one_disk_share_it_and_the_synthesized_disk_does_not_count() {
		let registry = registry();
		let disk = |name: &str| registry.physical_disk(&[name]);
		let internal = disk("disk0s2").unwrap();
		for name in ["disk0", "disk0s1", "disk3", "disk3s1", "disk3s5"] {
			assert_eq!(disk(name).as_ref(), Some(&internal), "{name}");
		}
		let backup = disk("disk4s2").unwrap();
		assert_eq!(disk("disk5s1").as_ref(), Some(&backup));
		assert_eq!(disk("disk4s1").as_ref(), Some(&backup));
		assert_eq!(physical_disk::share_a_disk(&internal, &backup), Some(false));
		assert_eq!(disk("disk6s1"), None, "an image is a file on another disk");
		assert_eq!(disk("disk9"), None);
		assert_eq!(registry.physical_disk(&[] as &[&str]), None);
		// A Fusion drive is lost with either of its disks.
		let fusion = registry.physical_disk(&["disk0s2", "disk4s2"]).unwrap();
		for part in [&internal, &backup] {
			assert_eq!(physical_disk::share_a_disk(&fusion, part), Some(true));
		}
		assert_eq!(registry.physical_disk(&["disk0s2", "disk6s1"]), None);
	}

	#[test]
	fn a_usb_disk_is_the_one_that_linux_and_windows_see() {
		let linux = DiskAnswers {
			model: "Seagate BUP Slim BK".into(),
			usb: Some(UsbAnswers {
				vendor: 0x0bc2,
				product: 0xab24,
				serial: Some("NA9ABCDE".into()),
			}),
			..Default::default()
		};
		assert_eq!(
			registry().physical_disk(&["disk4s2"]),
			physical_disk::identity(&[linux])
		);
		let nvme = DiskAnswers {
			serial: Some("0BA01234C5678D90".into()),
			..Default::default()
		};
		assert_eq!(
			registry().physical_disk(&["disk0s2"]),
			physical_disk::identity(&[nvme])
		);
	}

	#[test]
	fn a_disk_that_says_too_little_stays_unknown() {
		let bridge = |serial| storage("External", serial, ("USB", "External"), media("disk4", &[]));
		// No USB device above it, so nobody knows whose serial number this is.
		let lost = Registry::recorded(&trees(&[bridge(Some("ABCD1234"))]), b"");
		assert_eq!(lost.physical_disk(&["disk4"]), None);
		let silent = bridge(None);
		let above = usb(1, 2, None, &[silent.clone()]);
		let silent = Registry::recorded(&trees(&[silent]), &trees(&[above]));
		assert_eq!(silent.physical_disk(&["disk4"]), None);
		for broken in [&b""[..], b"not a list", b"<plist><dict/></plist>"] {
			let registry = Registry::recorded(broken, broken);
			assert_eq!(registry.physical_disk(&["disk0s2"]), None);
		}
	}

	#[test]
	fn an_apfs_volume_names_its_physical_stores() {
		let apfs = "\
   Device Identifier:         disk3s5
   APFS Container:            disk3
   APFS Physical Store:       disk0s2
   Fusion Drive:              No
";
		assert_eq!(stores_of(apfs), ["disk0s2"]);
		assert_eq!(stores_of("   Device Identifier:   disk4s1\n"), ["disk4s1"]);
		assert!(stores_of("").is_empty());
	}
}
