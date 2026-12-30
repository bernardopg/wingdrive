import {describe, expect, test} from 'bun:test';
import type {AccessQuestion, AccessRequest, DeviceAccess, DeviceLibrary, LibraryAccess, LibraryDevice} from './generated/types';
import {
	accessProblem,
	currentChoice,
	everythingRole,
	givenRoles,
	libraryDevices,
	needsManager,
	nextQuestion,
	onlyLibraries,
	roleSource,
	startsToManage,
	unchangedText,
	waitingAnswers,
	whoCanChange,
	withLibrary
} from './libraryAccess';

const library = (overrides: Partial<DeviceLibrary> = {}): DeviceLibrary => ({
	library_id: 'photos',
	library_name: 'Photos',
	role: null,
	given: null,
	every_paired_device: null,
	can_change: true,
	manager_name: null,
	...overrides
});

const device = (overrides: Partial<DeviceAccess> = {}): DeviceAccess => ({
	device_id: 'phone',
	device_name: 'Phone',
	choice: null,
	introduced: false,
	libraries: [library()],
	...overrides
});

const listed = (overrides: Partial<LibraryDevice> = {}): LibraryDevice => ({
	device_id: 'phone',
	name: 'Phone',
	kind: 'Mobile',
	joined_at: '2026-01-02T00:00:00Z',
	this_device: false,
	paired: true,
	role: null,
	since: null,
	...overrides
});

const access = (overrides: Partial<LibraryAccess> = {}): LibraryAccess => ({
	library_id: 'photos',
	library_name: 'Photos',
	manager_name: null,
	managed_here: false,
	code: null,
	every_paired_device: null,
	devices: [listed({device_id: 'laptop', name: 'Laptop', this_device: true}), listed()],
	...overrides
});

const request = (id: string, question: AccessQuestion, overrides: Partial<AccessRequest> = {}): AccessRequest => ({
	id,
	device_id: 'phone',
	device_name: 'Phone',
	at: '2026-12-29T10:00:00Z',
	question,
	...overrides
});

const manager: AccessQuestion = {
	type: 'manager',
	library_id: 'photos',
	library_name: 'Photos',
	code: '1234 5678 9012',
	replaces: false
};

describe('the answer about a device', () => {
	test('is read from the three forms of the core', () => {
		expect(currentChoice({choice: null})).toBeNull();
		expect(currentChoice({choice: {everything: 'viewer'}})).toBe('everything');
		expect(currentChoice({choice: 'chosen'})).toBe('chosen');
		expect(currentChoice({choice: 'nothing'})).toBe('nothing');
		expect(everythingRole({choice: {everything: 'viewer'}})).toBe('viewer');
		expect(everythingRole({choice: 'chosen'})).toBeNull();
		expect(everythingRole({choice: null})).toBeNull();
	});

	test('says where a role comes from, and the larger one counts', () => {
		expect(roleSource(library())).toBeNull();
		expect(roleSource(library({role: 'editor', given: 'editor', every_paired_device: 'viewer'}))).toBe('device');
		expect(roleSource(library({role: 'editor', given: 'viewer', every_paired_device: 'editor'}))).toBe('every_paired_device');
		expect(roleSource(library({role: 'viewer', given: 'viewer', every_paired_device: 'viewer'}))).toBe('both');
		// "Nothing" is a veto: the roles are still there and count for nothing.
		expect(roleSource(library({role: null, given: 'editor'}))).toBeNull();
	});

	test('says who can change it', () => {
		expect(whoCanChange(library())).toEqual({kind: 'this_computer'});
		expect(whoCanChange(library({can_change: false, manager_name: 'Server'}))).toEqual({
			kind: 'another_computer',
			name: 'Server'
		});
		expect(whoCanChange(library({can_change: false}))).toEqual({kind: 'nobody_yet'});
		expect(whoCanChange(library({can_change: false, given: 'manager', manager_name: 'Phone'}))).toEqual({
			kind: 'the_device'
		});
	});
});

describe('the list of libraries that is sent', () => {
	const present = device({
		libraries: [
			library({given: 'viewer', role: 'viewer'}),
			library({library_id: 'work', library_name: 'Work', every_paired_device: 'viewer', role: 'viewer'}),
			library({library_id: 'server', library_name: 'Server', can_change: false, manager_name: 'Server', given: 'viewer', role: 'viewer'}),
			library({library_id: 'own', library_name: 'Own', can_change: false, manager_name: 'Phone', given: 'manager', role: 'manager'})
		]
	});

	test('has what was given to the device, not what every paired device has', () => {
		expect(givenRoles(present)).toEqual({photos: 'viewer', server: 'viewer'});
	});

	test('keeps a library that another computer manages as it is', () => {
		expect(onlyLibraries(present, {photos: 'editor', server: 'editor'})).toEqual({
			type: 'libraries',
			libraries: [
				{library_id: 'photos', role: 'editor'},
				{library_id: 'server', role: 'viewer'}
			]
		});
	});

	test('changes one library and keeps the others', () => {
		expect(withLibrary(present, 'work', 'editor')).toEqual({
			type: 'libraries',
			libraries: [
				{library_id: 'photos', role: 'viewer'},
				{library_id: 'work', role: 'editor'},
				{library_id: 'server', role: 'viewer'}
			]
		});
		expect(withLibrary(present, 'photos', null)).toEqual({
			type: 'libraries',
			libraries: [{library_id: 'server', role: 'viewer'}]
		});
	});

	test('names the libraries that this computer starts to manage', () => {
		const names = (roles: Record<string, 'viewer' | 'editor'> | 'everything') =>
			startsToManage(
				device({libraries: [library(), library({library_id: 'work', manager_name: 'Laptop'}), library({library_id: 'old', can_change: false})]}),
				roles
			).map((found) => found.library_id);
		expect(names({})).toEqual([]);
		expect(names({photos: 'viewer', work: 'viewer', old: 'viewer'})).toEqual(['photos']);
		expect(names('everything')).toEqual(['photos']);
	});
});

test('each cause of an unchanged library is a key of its own', () => {
	expect(unchangedText({type: 'not_manager', manager_name: 'Server'})).toEqual({key: 'notManager', name: 'Server'});
	expect(unchangedText({type: 'no_manager_yet'})).toEqual({key: 'noManagerYet'});
	expect(unchangedText({type: 'manager'})).toEqual({key: 'manager'});
	expect(unchangedText({type: 'every_paired_device', role: 'editor'})).toEqual({key: 'everyPairedDevice', role: 'editor'});
});

describe('the devices of a library', () => {
	test('one that has access and never joined gets its ID back', () => {
		const tablet = device({
			device_id: 'tablet',
			device_name: 'Tablet',
			libraries: [library({given: 'viewer', role: 'viewer'})]
		});
		const row = listed({device_id: null, name: 'Tablet', paired: false, role: 'viewer', joined_at: null});
		const rows = libraryDevices(access({devices: [listed(), row]}), [device(), tablet]);
		expect(rows.map(({device_id, paired, joined}) => ({device_id, paired, joined}))).toEqual([
			{device_id: 'phone', paired: true, joined: true},
			{device_id: 'tablet', paired: true, joined: false}
		]);
	});

	test('two with one name get one ID each, and another role is another device', () => {
		const tablet = (id: string) =>
			device({device_id: id, device_name: 'Tablet', libraries: [library({given: 'viewer', role: 'viewer'})]});
		const row = listed({device_id: null, name: 'Tablet', paired: false, role: 'viewer'});
		const ids = libraryDevices(access({devices: [row, row, {...row, role: 'editor'}]}), [tablet('a'), tablet('b')]);
		expect(ids.map((found) => found.device_id)).toEqual(['a', 'b', null]);
	});
});

describe('what waits for an answer', () => {
	test('a library waits only while it is on several devices and nobody manages it', () => {
		expect(needsManager(access())).toBe(true);
		expect(needsManager(access({manager_name: 'Laptop'}))).toBe(false);
		expect(needsManager(access({devices: [listed({this_device: true})]}))).toBe(false);
	});

	test('managers come first, then libraries, copies and devices', () => {
		const waiting = waitingAnswers({
			requests: [
				request('copy', {type: 'library', library_id: 'music', library_name: 'Music'}),
				request('second', {...manager, library_id: 'work'}, {at: '2026-12-29T12:00:00Z'}),
				request('first', {...manager, library_id: 'films'}, {at: '2026-12-29T11:00:00Z'})
			],
			libraries: [access(), access({library_id: 'done', manager_name: 'Laptop'})],
			devices: [device({device_id: 'tablet', device_name: 'Tablet'})]
		});
		expect(waiting.map((item) => item.id)).toEqual([
			'request:first',
			'request:second',
			'setup:photos',
			'request:copy',
			'device:tablet'
		]);
	});

	test('a library that another computer asks to manage is one question, not two', () => {
		const waiting = waitingAnswers({requests: [request('r', manager)], libraries: [access()]});
		expect(waiting.map((item) => item.id)).toEqual(['request:r']);
	});

	test('a device waits in the list of its library first', () => {
		expect(waitingAnswers({libraries: [access()], devices: [device()]}).map((item) => item.id)).toEqual(['setup:photos']);
		expect(waitingAnswers({libraries: [access({manager_name: 'Laptop'})], devices: [device()]}).map((item) => item.id)).toEqual([
			'device:phone'
		]);
	});

	test('a device with an answer or with access does not wait', () => {
		const devices = [
			device({choice: 'nothing'}),
			device({libraries: [library({role: 'viewer', every_paired_device: 'viewer'})]})
		];
		expect(waitingAnswers({devices})).toEqual([]);
		// Its question ended with the answer, also when the list of questions is older.
		expect(waitingAnswers({devices: [devices[0]!], requests: [request('look', {type: 'look'})]})).toEqual([]);
	});

	test('a device that asked waits also when it brought a library that it manages', () => {
		const guest = device({libraries: [library(), library({library_id: 'music', given: 'manager', role: 'manager', can_change: false})]});
		expect(waitingAnswers({devices: [guest]})).toEqual([]);
		expect(waitingAnswers({devices: [guest], requests: [request('look', {type: 'look'})]}).map((item) => item.id)).toEqual(['request:look']);
	});

	test('the next question is one that was not shown, and a device interrupts only when it asked', () => {
		const quiet = waitingAnswers({devices: [device()]});
		expect(nextQuestion(quiet, new Set())).toBeNull();
		const asked = waitingAnswers({
			devices: [device()],
			requests: [request('look', {type: 'look'})],
			libraries: [access({devices: [listed({device_id: 'laptop', this_device: true}), listed({device_id: 'server'})]})]
		});
		expect(nextQuestion(asked, new Set())?.id).toBe('setup:photos');
		expect(nextQuestion(asked, new Set(['setup:photos']))).toMatchObject({kind: 'device', id: 'request:look', asked: true});
		expect(nextQuestion(asked, new Set(['setup:photos', 'request:look']))).toBeNull();
	});
});

describe('why something about access did not work', () => {
	const kind = (text: string) => accessProblem(new Error(text));

	test('knows an older version by the name of the operation', () => {
		expect(kind('Unknown method: query:access.devices')).toEqual({kind: 'old_version'});
		expect(kind('Operation failed: Unknown method: action:access.set_device.input')).toEqual({kind: 'old_version'});
		expect(kind('Unknown method: query:search.files').kind).toBe('other');
	});

	test('knows the reasons that a person can act on', () => {
		const denied = "Permission denied for action 'access': ";
		expect(kind(`${denied}Only the computer that manages this library can change who has access: Dad: old PC`)).toEqual({
			kind: 'not_manager',
			name: 'Dad: old PC'
		});
		expect(kind(`${denied}Only the computer that manages this library can change who has access`)).toEqual({
			kind: 'not_manager',
			name: ''
		});
		expect(kind(`${denied}This library is also on other devices and nobody manages it yet. Name this computer as its manager first, with \`wing access manage\``)).toEqual({kind: 'no_manager_yet'});
		expect(kind(`${denied}This request is no longer open`)).toEqual({kind: 'gone'});
		expect(kind('Internal error: Remote device failed to create library: Waiting for an answer on the other device')).toEqual({kind: 'waiting'});
		expect(kind('Internal error: Remote device failed to create library: Access denied')).toEqual({kind: 'not_let_in'});
		expect(kind("Permission denied for action 'join': Server does not give this device access to the library, or cannot be reached. Allow it there first")).toEqual({kind: 'not_let_in'});
		expect(kind('Device 0f8fad5b-d9cb-469f-a165-70867728950e not found')).toEqual({kind: 'unpaired'});
		expect(kind('Internal error: Networking not initialized')).toEqual({kind: 'network_off'});
	});

	test('keeps the entire manager name, including a repeated prefix and a newline', () => {
		const prefix = 'Only the computer that manages this library can change who has access';
		const name = prefix + ': office\nPC';
		expect(kind(prefix + ': ' + name)).toEqual({kind: 'not_manager', name});
		expect(kind(prefix + ': ').kind).toBe('other');
		expect(kind(prefix + ' elsewhere').kind).toBe('other');
	});

	test('keeps any other text', () => {
		expect(accessProblem('disk full')).toEqual({kind: 'other', text: 'disk full'});
	});
});
