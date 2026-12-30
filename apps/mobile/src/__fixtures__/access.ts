import type {
	AccessQuestion, AccessRequest, DeviceAccess, DeviceLibrary, LibraryAccess, LibraryDevice,
} from "@wingdrive/ts-client/generated/types";

export const CODE = "0417 9283 5560";

/** A library of this phone that the device has nothing in. */
export const library = (name: string, fields: Partial<DeviceLibrary> = {}): DeviceLibrary => ({
	library_id: name.toLowerCase(), library_name: name, role: null, given: null, every_paired_device: null,
	can_change: true, manager_name: null, ...fields,
});

/** A paired device that nobody answered about. */
export const device = (name: string, fields: Partial<DeviceAccess> = {}): DeviceAccess => ({
	device_id: name.toLowerCase(), device_name: name, choice: null, introduced: false, libraries: [library("Photos")], ...fields,
});

/** A registered device of a library, paired with this phone and not confirmed. */
export const member = (name: string, fields: Partial<LibraryDevice> = {}): LibraryDevice => ({
	device_id: name.toLowerCase(), name, kind: "Desktop", joined_at: "2026-03-04T12:00:00Z",
	this_device: false, paired: true, role: null, since: null, ...fields,
});

export const phone = (fields: Partial<LibraryDevice> = {}) =>
	member("Pocket", { kind: "Mobile", this_device: true, paired: false, ...fields });

/** A library that is on the phone and on "Desk", and that nobody manages. */
export const libraryAccess = (name: string, fields: Partial<LibraryAccess> = {}): LibraryAccess => ({
	library_id: name.toLowerCase(), library_name: name, manager_name: null, managed_here: false, code: null,
	every_paired_device: null, devices: [phone(), member("Desk")], ...fields,
});

export const request = (id: string, question: AccessQuestion, name = "Desk"): AccessRequest => ({
	id, device_id: name.toLowerCase(), device_name: name, at: "2026-12-29T10:00:00Z", question,
});

export const wantsToManage = (id: string, name = "Photos", replaces = false) =>
	request(id, { type: "manager", library_id: name.toLowerCase(), library_name: name, code: CODE, replaces });
