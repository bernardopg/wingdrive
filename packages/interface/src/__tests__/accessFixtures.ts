/** Answers of `access.*` for tests. Override only what a test is about. */
import type {
	AccessQuestion,
	AccessRequest,
	DeviceAccess,
	DeviceLibrary,
	LibraryAccess,
	LibraryDevice,
	PairedDeviceInfo
} from '@wingdrive/ts-client';
import {run} from './harness';

export const DEVICES = 'query:access.devices';
export const LIBRARY = 'query:access.library';
export const REQUESTS = 'query:access.requests';
export const SET_DEVICE = 'action:access.set_device.input';
export const MANAGE = 'action:access.manage_library.input';
export const EVERY_PAIRED = 'action:access.set_every_paired_device.input';
export const ANSWER = 'action:access.answer_request.input';

export const deviceLibrary = (overrides: Partial<DeviceLibrary> = {}): DeviceLibrary => ({
	library_id: 'library-1',
	library_name: 'Photos',
	role: null,
	given: null,
	every_paired_device: null,
	can_change: true,
	manager_name: 'Laptop',
	...overrides
});

export const deviceAccess = (overrides: Partial<DeviceAccess> = {}): DeviceAccess => ({
	device_id: 'phone',
	device_name: 'Phone',
	choice: null,
	introduced: false,
	libraries: [deviceLibrary()],
	...overrides
});

export const libraryDevice = (overrides: Partial<LibraryDevice> = {}): LibraryDevice => ({
	device_id: 'phone',
	name: 'Phone',
	kind: 'Mobile',
	joined_at: '2026-03-01T12:00:00Z',
	this_device: false,
	paired: true,
	role: null,
	since: null,
	...overrides
});

export const thisDevice = libraryDevice({device_id: 'laptop', name: 'Laptop', kind: 'Laptop', this_device: true, paired: false});

/** A library on several devices after the update: nobody manages it. */
export const libraryAccess = (overrides: Partial<LibraryAccess> = {}): LibraryAccess => ({
	library_id: 'library-1',
	library_name: 'Photos',
	manager_name: null,
	managed_here: false,
	code: null,
	every_paired_device: null,
	devices: [thisDevice, libraryDevice()],
	...overrides
});

/** The same library after this computer became its manager. */
export const managedLibrary = (overrides: Partial<LibraryAccess> = {}): LibraryAccess =>
	libraryAccess({
		manager_name: 'Laptop',
		managed_here: true,
		code: '1234 5678 9012',
		devices: [{...thisDevice, role: 'manager'}, libraryDevice({role: 'editor'})],
		...overrides
	});

export const managerQuestion = (overrides: Partial<Extract<AccessQuestion, {type: 'manager'}>> = {}) =>
	({
		type: 'manager',
		library_id: 'library-1',
		library_name: 'Photos',
		code: '1234 5678 9012',
		replaces: false,
		...overrides
	}) satisfies AccessQuestion;

export const accessRequest = (overrides: Partial<AccessRequest> = {}): AccessRequest => ({
	id: 'request-1',
	device_id: 'server',
	device_name: 'Server',
	at: '2026-12-29T10:00:00Z',
	question: managerQuestion(),
	...overrides
});

export const pairedDevice = (overrides: Partial<PairedDeviceInfo> = {}): PairedDeviceInfo =>
	({
		id: 'phone',
		name: 'Phone',
		deviceType: 'Mobile',
		osVersion: 'Android',
		appVersion: '3.21.0',
		isConnected: true,
		lastSeen: '2026-12-29T10:00:00Z',
		...overrides
	}) as PairedDeviceInfo;

export const pairedDevices = (...devices: PairedDeviceInfo[]) => ({
	devices,
	unpairedCallers: [],
	total: devices.length,
	connected: devices.length
});

/** How a core before 3.21 answers. */
export const unknownMethod = (method: string) => () => {
	throw new Error(`Unknown method: ${method}`);
};

/** Chooses an option of a `<select>` the way a person does. */
export async function pick(element: HTMLSelectElement, value: string) {
	await run(() => {
		Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, 'value')!.set!.call(element, value);
		element.dispatchEvent(new Event('change', {bubbles: true}));
	});
}

/** The `<select>` with this name. */
export function roleSelect(label: string): HTMLSelectElement {
	const all = [...document.body.querySelectorAll('select')];
	const found = all.find((element) => element.getAttribute('aria-label') === label);
	if (!found) throw new Error(`no select "${label}". Found: ${JSON.stringify(all.map((element) => element.getAttribute('aria-label')))}`);
	return found;
}
