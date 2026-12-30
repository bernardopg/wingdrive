import {afterEach, describe, expect, test} from 'bun:test';
import {allByRole, button, cleanup, click, fakeDaemon, mount, openDialog, run, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {
	accessRequest,
	DEVICES,
	libraryAccess,
	libraryDevice,
	LIBRARY,
	MANAGE,
	managedLibrary,
	managerQuestion,
	pick,
	REQUESTS,
	roleSelect,
	thisDevice,
	unknownMethod
} from '../../__tests__/accessFixtures';

const {Dialogs} = await import('@wingdrive/primitives');
const {openManageLibrary} = await import('./ManageLibraryDialog');

afterEach(cleanup);

const page = () => document.body.textContent ?? '';
const tablet = libraryDevice({device_id: 'tablet', name: 'Tablet', kind: 'Tablet'});
const old = libraryDevice({device_id: 'old', name: 'Old PC', kind: 'Windows', paired: false});
const waiting = libraryAccess({devices: [thisDevice, libraryDevice(), tablet, old]});

async function open(library: Answer = waiting, answers: Record<string, Answer> = {}, language = 'en') {
	const daemon = fakeDaemon({
		[LIBRARY]: library,
		'query:network.pair.status': {sessions: []},
		[DEVICES]: [],
		[REQUESTS]: [],
		...answers
	});
	await mount(<Dialogs />, {daemon, language});
	await openDialog(() => openManageLibrary('library-1', 'Photos'));
	return daemon;
}

const toDevices = async () => {
	await waitForText('Who manages “Photos”?');
	await click(button('Use this computer'));
	await waitForText('Which devices may use “Photos”?');
};

describe('the way through the update on the computer that will manage', () => {
	test('says what waits, that nothing is lost, and what a broken manager means, before anything is named', async () => {
		const daemon = await open();
		await waitForText('This library is on several devices.');
		expect(page()).toContain('Nothing is lost.');
		expect(page()).toContain('If this computer breaks, everybody keeps the access they have, and nobody can change it.');
		await click(button('Not now'));
		await waitFor(() => !document.querySelector('[role=dialog]'), 'the dialog to close');
		expect(daemon.callsTo(MANAGE)).toEqual([]);
	});

	test('lists the devices with kind and date, and none is selected', async () => {
		await open();
		await toDevices();
		expect(page()).toContain('Phone · Has the library since Mar 1, 2026');
		expect(page()).toContain('Windows · Has the library since');
		expect(roleSelect('What Phone may do').value).toBe('');
		expect(roleSelect('What Tablet may do').value).toBe('');
		expect(page()).toContain('No device chosen.');
		expect(page()).not.toContain('This computer ·');
	});

	test('a device that is not paired cannot be confirmed, and says what to do', async () => {
		await open();
		await toDevices();
		expect(page()).toContain('Not paired with this computer, so it cannot be confirmed. Pair it first.');
		expect(document.body.querySelectorAll('select')).toHaveLength(2);
		await click(button('Pair it: Old PC'));
		await waitForText('Device Pairing');
		await waitFor(() => !page().includes('Which devices may use'), 'the list to give way to the pairing');
		await click(button('Close'));
		await waitForText('Which devices may use “Photos”?');
	});

	test('"These are all mine" selects every paired device, and the core decides what comes out', async () => {
		const daemon = await open(waiting, {
			[MANAGE]: managedLibrary({
				devices: [thisDevice, libraryDevice({role: 'editor'}), {...tablet, role: 'viewer'}, old]
			})
		});
		await toDevices();
		await pick(roleSelect('What Tablet may do'), 'viewer');
		await click(button('These are all mine'));
		expect(roleSelect('What Phone may do').value).toBe('editor');
		expect(roleSelect('What Tablet may do').value).toBe('viewer');
		expect(daemon.callsTo(MANAGE)).toEqual([]);
		await click(button('Save'));
		await waitForText('This computer manages “Photos” now');
		expect(daemon.callsTo(MANAGE)).toEqual([
			{
				library_id: 'library-1',
				all: false,
				devices: [
					{device_id: 'phone', role: 'editor'},
					{device_id: 'tablet', role: 'viewer'}
				]
			}
		]);
		expect(document.querySelector('output')!.textContent).toBe('1234 5678 9012');
		expect(page()).toContain('It must show the same number');
		expect(page()).not.toContain('Old PC');
	});

	test('a choice can be taken back before it is saved', async () => {
		const daemon = await open(waiting, {[MANAGE]: managedLibrary({devices: [thisDevice]})});
		await toDevices();
		await pick(roleSelect('What Phone may do'), 'editor');
		await pick(roleSelect('What Phone may do'), '');
		await click(button('Save'));
		await waitForText('No other device has access yet.');
		expect(daemon.callsTo(MANAGE)).toEqual([{library_id: 'library-1', devices: [], all: false}]);
	});

	test('a failure keeps the choices and names no manager', async () => {
		await open(waiting, {
			[MANAGE]: () => {
				throw new Error('Permission denied for action \'access\': Only the computer that manages this library can change who has access: Server');
			}
		});
		await toDevices();
		await pick(roleSelect('What Phone may do'), 'viewer');
		await click(button('Save'));
		await waitForText('Server manages this library. Change it there.');
		expect(roleSelect('What Phone may do').value).toBe('viewer');
		expect(page()).not.toContain('This computer manages');
	});

	test('another computer was faster', async () => {
		const daemon = await open();
		await toDevices();
		daemon.answer(LIBRARY, libraryAccess({manager_name: 'Server', code: '1111 2222 3333'}));
		await run(() => daemon.emit({AccessChanged: {library_id: 'library-1', device_id: null}}));
		await waitForText('Server manages “Photos” now.');
		expect(allByRole('button', 'Save')).toHaveLength(0);
	});

	test('gives way to a computer that asks to manage the library', async () => {
		const daemon = await open();
		await toDevices();
		daemon.answer(REQUESTS, [accessRequest()]);
		await run(() => daemon.emit({AccessRequested: {request: accessRequest()}}));
		await waitForText('Server wants to manage “Photos”');
		await waitFor(() => !page().includes('Which devices may use'), 'the list to close');
		expect(document.querySelectorAll('[role=dialog]')).toHaveLength(1);
		expect(daemon.callsTo(MANAGE)).toEqual([]);
	});

	test('a question about another library does not disturb', async () => {
		await open(waiting, {[REQUESTS]: [accessRequest({question: managerQuestion({library_id: 'films', library_name: 'Films'})})]});
		await toDevices();
		expect(page()).not.toContain('wants to manage');
	});

	test('a device that joins or is paired meanwhile appears', async () => {
		const daemon = await open(libraryAccess({devices: [thisDevice, old]}));
		await toDevices();
		expect(allByRole('button', 'These are all mine')).toHaveLength(0);
		daemon.answer(LIBRARY, libraryAccess({devices: [thisDevice, {...old, paired: true}]}));
		await run(() => daemon.emit({PairedDevicesChanged: {device_id: 'old'}}));
		await waitFor(() => allByRole('button', 'These are all mine').length === 1, 'the paired device');
		expect(roleSelect('What Old PC may do').value).toBe('');
	});

	test('an older core and a failed request', async () => {
		await open(unknownMethod('query:access.library'));
		await waitForText('This window is connected to an older WingDrive.');
		cleanup();
		await open(() => {
			throw new Error('Failed to fetch');
		});
		await waitForText('Check that WingDrive is running');
		expect(allByRole('button', 'Use this computer')).toHaveLength(0);
	});

	test('in Portuguese', async () => {
		await open(waiting, {}, 'pt');
		await waitForText('Quem gerencia “Photos”?');
		await click(button('Usar este computador'));
		await waitForText('São todos meus');
		expect(roleSelect('O que Phone pode fazer').textContent).toBe('Sem acessoPode verPode editar');
	});
});
