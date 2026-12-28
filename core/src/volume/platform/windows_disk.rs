//! # Physical disks on Windows
//!
//! A drive letter belongs to a volume, and a volume lies on one or more extents of disks. Windows
//! numbers the disks in the order they appear, so the number only leads to the device, and the
//! device says what it is.
//!
//! The functions with system calls copy the answers into a [`DiskRecord`], byte for byte. Everything
//! after that reads those bytes, so the tests run on every system.

use crate::volume::physical_disk::{DiskAnswers, UsbAnswers};

/// `STORAGE_BUS_TYPE`, as far as it matters who answers for a disk.
mod bus {
	pub const USB: u32 = 7;
	pub const ISCSI: u32 = 9;
	pub const SD: u32 = 12;
	pub const MMC: u32 = 13;
	pub const VIRTUAL: u32 = 14;
	pub const FILE_BACKED_VIRTUAL: u32 = 15;
	pub const SPACES: u32 = 16;
	pub const NVME: u32 = 17;
	pub const NVME_OVER_FABRICS: u32 = 20;
}

/// The answers of one disk to `IOCTL_STORAGE_QUERY_PROPERTY`. An answer that did not come is empty.
#[derive(Debug, Clone, Default)]
pub struct DiskRecord {
	/// `STORAGE_DEVICE_DESCRIPTOR`: bus, model and serial number.
	pub descriptor: Vec<u8>,
	/// `STORAGE_DEVICE_ID_DESCRIPTOR`: the world wide names.
	pub identifiers: Vec<u8>,
	/// `STORAGE_PROTOCOL_DATA_DESCRIPTOR` with the Identify Controller structure of an NVMe drive.
	pub controller: Vec<u8>,
	/// Instance ID of the USB device that the disk is behind.
	pub usb_device: Option<String>,
}

fn number(bytes: &[u8], at: usize) -> Option<u32> {
	let bytes = bytes.get(at..at.checked_add(4)?)?;
	Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn short(bytes: &[u8], at: usize) -> Option<usize> {
	let bytes = bytes.get(at..at.checked_add(2)?)?;
	Some(u16::from_le_bytes(bytes.try_into().ok()?).into())
}

fn text(bytes: &[u8]) -> Option<String> {
	let end = bytes.iter().position(|b| *b == 0).unwrap_or(bytes.len());
	let text = String::from_utf8_lossy(&bytes[..end]).trim().to_string();
	(!text.is_empty()).then_some(text)
}

/// Numbers of the disks in a `VOLUME_DISK_EXTENTS`, each one once.
pub fn disks_of_extents(extents: &[u8]) -> Vec<u32> {
	const FIRST: usize = 8;
	const SIZE: usize = 24;

	let count = number(extents, 0).unwrap_or(0) as usize;
	let mut disks: Vec<u32> = extents
		.get(FIRST..)
		.unwrap_or_default()
		.chunks_exact(SIZE)
		.take(count)
		.filter_map(|extent| number(extent, 0))
		.collect();
	disks.sort_unstable();
	disks.dedup();
	disks
}

impl DiskRecord {
	/// `STORAGE_BUS_TYPE` of the disk.
	pub fn bus(&self) -> Option<u32> {
		number(&self.descriptor, 28)
	}

	/// Whether the disk is an NVMe drive, which answers a question of its own.
	pub fn is_nvme(&self) -> bool {
		self.bus() == Some(bus::NVME)
	}

	/// What the disk says about itself.
	pub fn answers(&self) -> DiskAnswers {
		let string = |offset_at: usize| {
			let at = usize::try_from(number(&self.descriptor, offset_at)?).ok()?;
			// Zero stands for a string that the disk does not have.
			text(self.descriptor.get(at..).filter(|_| at != 0)?)
		};
		let bus = self.bus();
		let hidden = matches!(
			bus,
			None | Some(
				bus::ISCSI
					| bus::VIRTUAL
					| bus::FILE_BACKED_VIRTUAL
					| bus::SPACES
					| bus::NVME_OVER_FABRICS
			)
		);
		let mut answers = DiskAnswers {
			hidden,
			model: [string(12), string(16)]
				.into_iter()
				.flatten()
				.collect::<Vec<_>>()
				.join(" "),
			wwn: self.world_wide_name(),
			..Default::default()
		};
		match bus {
			Some(bus::USB) => {
				let device = self.usb_device.as_deref().and_then(usb_answers);
				answers.usb = Some(device.unwrap_or_default());
			}
			// Linux names a card by a register that Windows does not show. Another name would
			// make one card look like two.
			Some(bus::SD | bus::MMC) => answers.wwn = None,
			// The descriptor has the identifier of the namespace in place of the serial number.
			Some(bus::NVME) => answers.serial = self.controller_serial(),
			// Behind a storage driver, an NVMe drive also has its identifier in this place:
			// `0025_3852_01B4_2F5C.`
			_ => answers.serial = string(24).filter(|serial| !serial.contains('_')),
		}
		answers
	}

	/// The first name that belongs to the disk and not to a port or a target.
	fn world_wide_name(&self) -> Option<String> {
		const EUI: u32 = 2;
		const NAA: u32 = 3;
		const BINARY: u32 = 1;
		const DEVICE: u32 = 0;

		let count = number(&self.identifiers, 8)?;
		let mut rest = self.identifiers.get(12..)?;
		let mut found: Vec<(u32, String)> = Vec::new();
		for _ in 0..count.min(64) {
			let (set, kind) = (number(rest, 0)?, number(rest, 4)?);
			let (size, next) = (short(rest, 8)?, short(rest, 10)?);
			if number(rest, 12)? == DEVICE && set == BINARY && matches!(kind, EUI | NAA) {
				found.push((kind, hex::encode(rest.get(16..16 + size)?)));
			}
			match rest.get(next..) {
				Some(following) if next > 0 => rest = following,
				_ => break,
			}
		}
		// A SATA disk can have both, and the other systems show the NAA name.
		found.sort_by_key(|(kind, _)| std::cmp::Reverse(*kind));
		let (kind, digits) = found.into_iter().next()?;
		let format = if kind == NAA { "naa" } else { "eui" };
		Some(format!("{format}.{digits}"))
	}

	/// Serial number in the Identify Controller structure.
	fn controller_serial(&self) -> Option<String> {
		/// Start of `ProtocolSpecificData`, from which its offsets count.
		const DATA: usize = 8;
		let offset = usize::try_from(number(&self.controller, DATA + 16)?).ok()?;
		let start = DATA.checked_add(offset)?.checked_add(4)?;
		text(self.controller.get(start..start.checked_add(20)?)?)
	}
}

/// Reads `USB\VID_0BC2&PID_AB24\NA9ABCDE`, and nothing else.
pub fn usb_answers(instance_id: &str) -> Option<UsbAnswers> {
	let id = instance_id.to_ascii_uppercase();
	let mut parts = id.split('\\');
	let (enumerator, device, instance) = (parts.next()?, parts.next()?, parts.next()?);
	// A function of a composite device. The device itself is above it.
	if enumerator != "USB" || device.contains("&MI_") {
		return None;
	}
	let field = |name: &str| {
		let digits = device.split('&').find_map(|part| part.strip_prefix(name))?;
		u16::from_str_radix(digits, 16).ok()
	};
	Some(UsbAnswers {
		vendor: field("VID_")?,
		product: field("PID_")?,
		// Windows makes up `5&2A9F3B1&0&3` for a device without a serial number.
		serial: (!instance.contains('&')).then(|| instance.to_string()),
	})
}

/// Instance ID of the device with this interface path, such as
/// `\\?\usbstor#disk&ven_seagate#na9abcde&0#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}`.
pub fn instance_of_interface(path: &str) -> Option<String> {
	let path = path.strip_prefix(r"\\?\")?;
	let (instance, _) = path.rsplit_once("#{")?;
	Some(instance.replace('#', r"\"))
}

#[cfg(windows)]
mod system {
	use std::{ffi::c_void, path::Path, ptr};

	use windows_sys::Win32::{
		Devices::DeviceAndDriverInstallation::{
			CM_Get_Device_IDW, CM_Get_Device_Interface_ListW, CM_Get_Device_Interface_List_SizeW,
			CM_Get_Parent, CM_Locate_DevNodeW, CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
			CM_LOCATE_DEVNODE_NORMAL, CR_SUCCESS,
		},
		Foundation::{
			CloseHandle, GetLastError, ERROR_INSUFFICIENT_BUFFER, ERROR_MORE_DATA, HANDLE,
			INVALID_HANDLE_VALUE,
		},
		Storage::FileSystem::{CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING},
		System::{
			Ioctl::{
				NVMeDataTypeIdentify, PropertyStandardQuery, ProtocolTypeNvme,
				StorageAdapterProtocolSpecificProperty, StorageDeviceIdProperty,
				StorageDeviceProperty, GUID_DEVINTERFACE_DISK, IOCTL_STORAGE_GET_DEVICE_NUMBER,
				IOCTL_STORAGE_QUERY_PROPERTY,
			},
			IO::DeviceIoControl,
		},
	};

	use super::{disks_of_extents, instance_of_interface, usb_answers, DiskRecord};

	/// `CTL_CODE(IOCTL_VOLUME_BASE, 0, METHOD_BUFFERED, FILE_ANY_ACCESS)`.
	const GET_DISK_EXTENTS: u32 = 0x0056_0000;

	struct Device(HANDLE);

	impl Device {
		/// Opens a device to ask about it. Without access to its data this needs no administrator.
		fn open(path: &str) -> Option<Self> {
			let path = wide(path);
			// SAFETY: `path` ends with NUL, and the other pointers may be null.
			let handle = unsafe {
				CreateFileW(
					path.as_ptr(),
					0,
					FILE_SHARE_READ | FILE_SHARE_WRITE,
					ptr::null(),
					OPEN_EXISTING,
					0,
					ptr::null_mut(),
				)
			};
			(handle != INVALID_HANDLE_VALUE).then_some(Self(handle))
		}

		/// The answer to a question, in a buffer that grows until it fits.
		fn ask(&self, code: u32, question: &[u8], room: usize) -> Option<Vec<u8>> {
			// The structures in the answer hold 64-bit numbers.
			let mut answer = vec![0_u64; room.div_ceil(8)];
			for _ in 0..8 {
				let size = u32::try_from(answer.len() * 8).ok()?;
				let mut written = 0;
				// SAFETY: the pointers and sizes describe `question` and `answer`, which live
				// until the call returns.
				let result = unsafe {
					DeviceIoControl(
						self.0,
						code,
						question.as_ptr().cast::<c_void>(),
						u32::try_from(question.len()).ok()?,
						answer.as_mut_ptr().cast::<c_void>(),
						size,
						&mut written,
						ptr::null_mut(),
					)
				};
				if result != 0 {
					let bytes = answer.iter().flat_map(|part| part.to_ne_bytes());
					return Some(bytes.take(written as usize).collect());
				}
				// SAFETY: it reads a number of this thread.
				let error = unsafe { GetLastError() };
				if !matches!(error, ERROR_MORE_DATA | ERROR_INSUFFICIENT_BUFFER) {
					return None;
				}
				answer.resize(answer.len() * 4, 0);
			}
			None
		}
	}

	impl Drop for Device {
		fn drop(&mut self) {
			// SAFETY: the handle is open and belongs to this value alone.
			unsafe { CloseHandle(self.0) };
		}
	}

	fn wide(text: &str) -> Vec<u16> {
		text.encode_utf16().chain([0]).collect()
	}

	/// Every disk that holds a part of the volume mounted here, or `None` when Windows does not
	/// say. A volume over several disks has a record for each one.
	pub fn disks_of(mount_point: &Path) -> Option<Vec<DiskRecord>> {
		let volume = crate::volume::fs::volume_guid(mount_point)?;
		// With the backslash at the end it would open the root folder.
		let volume = Device::open(volume.trim_end_matches('\\'))?;
		let extents = volume.ask(GET_DISK_EXTENTS, &[], 64)?;
		let disks = disks_of_extents(&extents);
		disks.into_iter().map(record).collect()
	}

	fn record(disk: u32) -> Option<DiskRecord> {
		let device = Device::open(&format!(r"\\.\PhysicalDrive{disk}"))?;
		let ask = |property: i32| {
			let question = [property as u32, PropertyStandardQuery as u32, 0];
			let question: Vec<u8> = question
				.iter()
				.flat_map(|part| part.to_le_bytes())
				.collect();
			device.ask(IOCTL_STORAGE_QUERY_PROPERTY, &question, 1024)
		};
		let mut record = DiskRecord {
			descriptor: ask(StorageDeviceProperty)?,
			identifiers: ask(StorageDeviceIdProperty).unwrap_or_default(),
			..Default::default()
		};
		if record.is_nvme() {
			record.controller = identify_controller(&device).unwrap_or_default();
		}
		record.usb_device = usb_device(disk);
		Some(record)
	}

	/// The Identify Controller structure of an NVMe drive, as the documentation of
	/// `STORAGE_PROTOCOL_SPECIFIC_DATA` asks for it: one buffer for the question and the answer.
	fn identify_controller(device: &Device) -> Option<Vec<u8>> {
		const CONTROLLER: u32 = 1;
		const SPECIFIC_DATA: u32 = 40;
		const IDENTIFY: u32 = 4096;
		let mut question = [
			StorageAdapterProtocolSpecificProperty as u32,
			PropertyStandardQuery as u32,
			ProtocolTypeNvme as u32,
			NVMeDataTypeIdentify as u32,
			CONTROLLER,
			0,
			SPECIFIC_DATA,
			IDENTIFY,
			0,
			0,
			0,
			0,
		]
		.iter()
		.flat_map(|part: &u32| part.to_le_bytes())
		.collect::<Vec<u8>>();
		let room = question.len() + IDENTIFY as usize;
		question.resize(room, 0);
		device.ask(IOCTL_STORAGE_QUERY_PROPERTY, &question, room)
	}

	/// The USB device that a disk is behind. The disk itself only has the name of its driver, so
	/// this follows the devices above it.
	fn usb_device(disk: u32) -> Option<String> {
		let path = disk_interfaces()
			.into_iter()
			.find(|path| device_number(path) == Some(disk))?;
		let id = wide(&instance_of_interface(&path)?);
		let mut node = 0;
		// SAFETY: `id` ends with NUL and `node` receives a number.
		let found = unsafe { CM_Locate_DevNodeW(&mut node, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) };
		if found != CR_SUCCESS {
			return None;
		}
		for _ in 0..8 {
			let mut parent = 0;
			// SAFETY: `parent` receives a number.
			if unsafe { CM_Get_Parent(&mut parent, node, 0) } != CR_SUCCESS {
				return None;
			}
			node = parent;
			// MAX_DEVICE_ID_LEN
			let mut name = [0_u16; 201];
			// SAFETY: the length is the one of `name`.
			let result =
				unsafe { CM_Get_Device_IDW(node, name.as_mut_ptr(), name.len() as u32, 0) };
			let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
			let name = String::from_utf16_lossy(&name[..end]);
			if result == CR_SUCCESS && usb_answers(&name).is_some() {
				return Some(name);
			}
		}
		None
	}

	/// Paths of the disks that are connected.
	fn disk_interfaces() -> Vec<String> {
		let class = GUID_DEVINTERFACE_DISK;
		let present = CM_GET_DEVICE_INTERFACE_LIST_PRESENT;
		let mut length = 0;
		// SAFETY: `length` receives a number, and no device is named.
		let result = unsafe {
			CM_Get_Device_Interface_List_SizeW(&mut length, &class, ptr::null(), present)
		};
		if result != CR_SUCCESS {
			return Vec::new();
		}
		// Room for a disk that is connected between the two calls.
		let mut list = vec![0_u16; length as usize + 512];
		// SAFETY: the length is the one of `list`.
		let result = unsafe {
			CM_Get_Device_Interface_ListW(
				&class,
				ptr::null(),
				list.as_mut_ptr(),
				list.len() as u32,
				present,
			)
		};
		if result != CR_SUCCESS {
			return Vec::new();
		}
		list.split(|c| *c == 0)
			.filter(|path| !path.is_empty())
			.map(String::from_utf16_lossy)
			.collect()
	}

	/// Number of a disk, from `STORAGE_DEVICE_NUMBER`.
	fn device_number(path: &str) -> Option<u32> {
		let answer = Device::open(path)?.ask(IOCTL_STORAGE_GET_DEVICE_NUMBER, &[], 16)?;
		super::number(&answer, 4)
	}
}

#[cfg(windows)]
pub use system::disks_of;

#[cfg(test)]
mod tests {
	use super::*;
	use crate::volume::physical_disk::{identity, share_a_disk};

	/// A `STORAGE_DEVICE_DESCRIPTOR` with its strings behind it, as Windows lays it out.
	fn descriptor(bus: u32, vendor: &str, product: &str, serial: &str) -> Vec<u8> {
		let mut strings = Vec::new();
		let mut offset = |text: &str| match text.is_empty() {
			true => 0_u32,
			false => {
				let at = 40 + strings.len() as u32;
				strings.extend(text.bytes().chain([0]));
				at
			}
		};
		let (vendor, product) = (offset(vendor), offset(product));
		let serial = offset(serial);
		let mut bytes = Vec::new();
		for field in [40_u32, 0, 0, vendor, product, 0, serial, bus, 0, 0] {
			bytes.extend(field.to_le_bytes());
		}
		let size = (bytes.len() + strings.len()) as u32;
		bytes[4..8].copy_from_slice(&size.to_le_bytes());
		bytes.extend(strings);
		bytes
	}

	/// A `STORAGE_DEVICE_ID_DESCRIPTOR` with (code set, type, association, identifier).
	fn identifiers(list: &[(u32, u32, u32, &[u8])]) -> Vec<u8> {
		let mut bytes = Vec::new();
		for field in [12_u32, 0, list.len() as u32] {
			bytes.extend(field.to_le_bytes());
		}
		for (position, (set, kind, association, id)) in list.iter().enumerate() {
			let padded = (16 + id.len()).next_multiple_of(4);
			let next = if position + 1 < list.len() { padded } else { 0 };
			let start = bytes.len();
			bytes.extend(set.to_le_bytes());
			bytes.extend(kind.to_le_bytes());
			bytes.extend((id.len() as u16).to_le_bytes());
			bytes.extend((next as u16).to_le_bytes());
			bytes.extend(association.to_le_bytes());
			bytes.extend(*id);
			bytes.resize(start + padded, 0);
		}
		bytes
	}

	fn controller(serial: &str, model: &str) -> Vec<u8> {
		let mut bytes = Vec::new();
		// Version, size, then STORAGE_PROTOCOL_SPECIFIC_DATA with the offset of the data.
		for field in [48_u32, 48 + 4096, 3, 1, 1, 0, 40, 4096, 0, 0, 0, 0] {
			bytes.extend(field.to_le_bytes());
		}
		bytes.extend([0x4d, 0x14, 0x4d, 0x14]);
		bytes.extend(format!("{serial:<20}{model:<40}").bytes());
		bytes.resize(48 + 4096, 0);
		bytes
	}

	const NAA: [u8; 8] = [0x50, 0x00, 0xc5, 0x00, 0xa1, 0xb2, 0xc3, 0xd4];
	const EUI: [u8; 8] = [0x00, 0x25, 0x38, 0x52, 0x01, 0xb4, 0x2f, 0x5c];

	#[test]
	fn the_extents_of_a_volume_name_each_disk_once() {
		let extents = |disks: &[u32]| {
			let mut bytes = (disks.len() as u64).to_le_bytes().to_vec();
			for disk in disks {
				for field in [u64::from(*disk), 1 << 20, 1 << 30] {
					bytes.extend(field.to_le_bytes());
				}
			}
			bytes
		};
		assert_eq!(disks_of_extents(&extents(&[2])), [2]);
		// A volume that was grown on its disk and then onto another one.
		assert_eq!(disks_of_extents(&extents(&[3, 0, 3])), [0, 3]);
		assert!(disks_of_extents(&extents(&[])).is_empty());
		assert_eq!(disks_of_extents(&extents(&[1, 2])[..40]), [1], "cut short");
		assert!(disks_of_extents(&[]).is_empty());
	}

	#[test]
	fn a_sata_disk_is_the_one_that_the_other_systems_see() {
		let windows = DiskRecord {
			descriptor: descriptor(11, "", "ST1000LM035-1RK172", "            WL1234AB"),
			identifiers: identifiers(&[
				(2, 1, 0, b"ATA     ST1000LM035-1RK172"),
				// The name of a port says nothing about the disk.
				(1, 3, 1, &[0x50; 8]),
				(1, 3, 0, &NAA),
			]),
			..Default::default()
		};
		let answers = windows.answers();
		assert_eq!(answers.wwn.as_deref(), Some("naa.5000c500a1b2c3d4"));
		assert_eq!(answers.serial.as_deref(), Some("WL1234AB"));
		assert_eq!(answers.model, "ST1000LM035-1RK172");
		let linux = DiskAnswers {
			model: "ATA ST1000LM035-1RK1".into(),
			wwn: Some("naa.5000c500a1b2c3d4".into()),
			serial: Some("WL1234AB".into()),
			..Default::default()
		};
		assert_eq!(identity(&[answers]), identity(&[linux]));
	}

	#[test]
	fn an_nvme_drive_answers_with_its_own_serial_number() {
		let mut drive = DiskRecord {
			descriptor: descriptor(17, "", "Samsung SSD 970 EVO", "0025_3852_01B4_2F5C."),
			identifiers: identifiers(&[(1, 2, 0, &EUI)]),
			controller: controller("S4X1NX0M123456", "Samsung SSD 970 EVO"),
			..Default::default()
		};
		assert!(drive.is_nvme());
		let answers = drive.answers();
		assert_eq!(answers.serial.as_deref(), Some("S4X1NX0M123456"));
		assert_eq!(answers.wwn.as_deref(), Some("eui.0025385201b42f5c"));
		let mut behind_driver = drive.clone();
		behind_driver.descriptor[28..32].copy_from_slice(&8_u32.to_le_bytes());
		assert_eq!(behind_driver.answers().serial, None);
		// Linux shows both. When the drive refuses the question here, one is enough.
		let linux = identity(std::slice::from_ref(&answers)).unwrap();
		drive.controller.clear();
		let refused = drive.answers();
		assert_eq!(refused.serial, None, "not the identifier in its place");
		assert_eq!(
			share_a_disk(&linux, &identity(&[refused]).unwrap()),
			Some(true)
		);
	}

	#[test]
	fn a_usb_disk_is_named_by_its_usb_device() {
		let disk = |usb: Option<&str>| DiskRecord {
			descriptor: descriptor(7, "Seagate", "BUP Slim BK", "NA9ABCDE"),
			usb_device: usb.map(Into::into),
			..Default::default()
		};
		let linux = DiskAnswers {
			usb: Some(UsbAnswers {
				vendor: 0x0bc2,
				product: 0xab24,
				serial: Some("NA9ABCDE".into()),
			}),
			..Default::default()
		};
		let known = disk(Some(r"USB\VID_0BC2&PID_AB24\NA9ABCDE"));
		assert_eq!(identity(&[known.answers()]), identity(&[linux]));
		// The serial number alone can belong to the bridge, or to another product.
		assert_eq!(identity(&[disk(None).answers()]), None);
	}

	#[test]
	fn a_disk_that_windows_makes_up_has_no_identity() {
		for (bus, vendor, product) in [
			(9, "", "iSCSI target"),
			(14, "Msft", "Disk"),
			(15, "", "VHD"),
			(16, "", "Storage Space"),
			(20, "", "Remote NVMe"),
			(12, "", "SD card"),
			(13, "", "eMMC"),
			(10, "Msft", "Virtual Disk"),
			(17, "", "VMware Virtual NVMe Disk"),
		] {
			let record = DiskRecord {
				descriptor: descriptor(bus, vendor, product, "ABCD12345678"),
				identifiers: identifiers(&[(1, 3, 0, &NAA)]),
				controller: controller("ABCD12345678", product),
				..Default::default()
			};
			assert_eq!(identity(&[record.answers()]), None, "bus {bus}");
		}
		assert_eq!(identity(&[DiskRecord::default().answers()]), None);
	}

	#[test]
	fn an_answer_that_is_cut_short_is_no_answer() {
		let whole = DiskRecord {
			descriptor: descriptor(11, "", "Disk", "WL1234AB"),
			identifiers: identifiers(&[(1, 2, 0, &EUI), (1, 3, 0, &NAA)]),
			controller: controller("S4X1NX0M123456", "Disk"),
			..Default::default()
		};
		assert_eq!(
			whole.answers().wwn.as_deref(),
			Some("naa.5000c500a1b2c3d4"),
			"the name that the other systems show"
		);
		for length in 0..whole.descriptor.len() {
			let descriptor = whole.descriptor[..length].to_vec();
			let _ = DiskRecord {
				descriptor,
				..whole.clone()
			}
			.answers();
		}
		for length in 0..whole.identifiers.len() {
			let identifiers = whole.identifiers[..length].to_vec();
			let _ = DiskRecord {
				identifiers,
				..whole.clone()
			}
			.answers();
		}
		for length in [0, 8, 27, 28, 60, 71, 72] {
			let controller = whole.controller[..length].to_vec();
			let serial = DiskRecord {
				controller,
				..whole.clone()
			}
			.controller_serial();
			assert_eq!(serial.is_some(), length == 72, "{length}");
		}
	}

	#[test]
	fn only_the_device_with_a_serial_number_of_its_own_names_a_usb_disk() {
		let serial = |id| usb_answers(id).map(|usb| usb.serial);
		assert_eq!(
			serial(r"USB\VID_0BC2&PID_AB24\NA9ABCDE"),
			Some(Some("NA9ABCDE".into()))
		);
		assert_eq!(serial(r"usb\vid_0781&pid_5567\5&2a9f3b1&0&3"), Some(None));
		for other in [
			r"USBSTOR\DISK&VEN_SEAGATE&PROD_BUP_SLIM_BK&REV_0304\NA9ABCDE&0",
			r"USB\VID_0BC2&PID_AB24&MI_00\6&1A2B3C&0&0000",
			r"USB\ROOT_HUB30\4&1A2B3C&0&0",
			r"PCI\VEN_8086&DEV_A36D\3&11583659&0&A0",
			"USB",
			"",
		] {
			assert_eq!(usb_answers(other), None, "{other}");
		}
	}

	#[test]
	fn an_interface_path_holds_the_instance_of_its_device() {
		assert_eq!(
			instance_of_interface(
				r"\\?\usbstor#disk&ven_seagate#na9abcde&0#{53f56307-b6bf-11d0-94f2-00a0c91efb8b}"
			)
			.as_deref(),
			Some(r"usbstor\disk&ven_seagate\na9abcde&0")
		);
		assert_eq!(instance_of_interface(r"\\.\PhysicalDrive0"), None);
	}

	/// Which disk it is depends on the computer. Windows has to answer, and always the same.
	#[cfg(windows)]
	#[test]
	fn the_system_drive_lies_on_a_disk() {
		let system = std::env::var("SystemDrive").unwrap_or("C:".into());
		let root = std::path::PathBuf::from(format!("{system}\\"));
		let read = || {
			let disks = disks_of(&root).expect("the extents of the system drive");
			assert!(!disks.is_empty());
			assert!(disks.iter().all(|disk| disk.bus().is_some()));
			identity(&disks.iter().map(DiskRecord::answers).collect::<Vec<_>>())
		};
		assert_eq!(read(), read());
	}
}
