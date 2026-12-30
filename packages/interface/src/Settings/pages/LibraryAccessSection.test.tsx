import {afterEach, describe, expect, test} from 'bun:test';
import {allByRole, button, byRole, cleanup, click, fakeDaemon, mount, run, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {
	deviceAccess,
	deviceLibrary,
	DEVICES,
	EVERY_PAIRED,
	LIBRARY,
	libraryAccess,
	libraryDevice,
	MANAGE,
	managedLibrary,
	pick,
	roleSelect,
	SET_DEVICE,
	thisDevice,
	unknownMethod
} from '../../__tests__/accessFixtures';
import type {DeviceAccess, LibraryAccess, SharingPolicy} from '@wingdrive/ts-client';

const {Dialogs, Toaster} = await import('@wingdrive/primitives');
const {LibraryAccessSection} = await import('./LibraryAccessSection');

afterEach(cleanup);

const page = () => document.body.textContent ?? '';
const everyPaired = () => byRole('switch', /^/) as HTMLButtonElement;
const editor = deviceLibrary({role: 'editor', given: 'editor'});

async function open(
	library: LibraryAccess | Answer,
	devices: DeviceAccess[] = [deviceAccess({choice: 'chosen', libraries: [editor]})],
	answers: Record<string, Answer> = {},
	policy: SharingPolicy = 'paired_devices',
	language = 'en'
) {
	const daemon = fakeDaemon({
		[LIBRARY]: library,
		[DEVICES]: devices,
		'query:network.pair.status': {sessions: []},
		'query:network.devices.list': {devices: [], unpairedCallers: [], total: 0, connected: 0},
		...answers
	});
	await mount(
		<>
			<LibraryAccessSection libraryId="library-1" policy={policy} />
			<Dialogs />
			<Toaster />
		</>,
		{daemon, language}
	);
	return daemon;
}

describe('who may use a library', () => {
	test('shows the manager, the number, the switch and each device with its role', async () => {
		await open(managedLibrary());
		await waitForText('Who may use this library');
		expect(page()).toContain('Only this computer changes who may use the library.');
		expect(document.querySelector('output')!.textContent).toBe('1234 5678 9012');
		expect(everyPaired().getAttribute('aria-checked')).toBe('false');
		expect(roleSelect('What Phone may do').value).toBe('editor');
		expect(page()).toContain('Phone · Has the library since Mar 1, 2026');
		expect(page()).toContain('Manages this library');
		expect(page()).toContain('A device keeps what it copied after its access ends.');
		expect(page()).toContain('nobody can change it');
	});

	test('says how it relates to the sharing policy', async () => {
		await open(managedLibrary());
		await waitForText('The sharing policy above comes first.');
		expect(page()).not.toContain('Sharing is off');
		cleanup();
		await open(managedLibrary(), [], {}, 'off');
		await waitForText('Sharing is off, so no other device can use this library now.');
	});

	test('a library on this computer alone says what the first access does', async () => {
		await open(libraryAccess({devices: [thisDevice]}), []);
		await waitForText('When you give a device access, this computer starts to manage it.');
		expect(page()).toContain('No other device uses this library.');
		expect(page()).toContain('Nobody yet');
		expect(everyPaired().disabled).toBe(false);
	});

	test('a library that waits for its manager opens the way through the update', async () => {
		await open(libraryAccess());
		await waitForText('Waiting for your answer');
		expect(everyPaired().disabled).toBe(true);
		expect(document.querySelectorAll('select')).toHaveLength(0);
		await click(button('Choose who manages it'));
		await waitForText('Who manages “Photos”?');
	});

	test('with another manager everything is shown and nothing can be changed', async () => {
		await open(
			libraryAccess({
				manager_name: 'Server',
				code: '1111 2222 3333',
				every_paired_device: 'viewer',
				devices: [{...thisDevice, role: 'editor'}, libraryDevice({role: 'viewer'})]
			})
		);
		await waitForText('Only Server changes who may use the library. Open WingDrive there to change it.');
		expect(page()).not.toContain('gives this computer no access');
		expect(everyPaired().getAttribute('aria-checked')).toBe('true');
		expect(everyPaired().disabled).toBe(true);
		expect(roleSelect('What every paired device may do').disabled).toBe(true);
		expect(document.querySelectorAll('select')).toHaveLength(1);
		const [, phone] = document.querySelectorAll('li');
		expect(phone!.textContent).toMatch(/^Phone.*Can view$/);
	});

	test('a computer that lost its access says so, and that its copy stays', async () => {
		await open(libraryAccess({manager_name: 'Server', code: '1111 2222 3333', devices: [thisDevice, libraryDevice({role: 'viewer'})]}));
		await waitForText('Server gives this computer no access now. Your copy stays here');
	});

	test('the switch starts with the smaller role and shows what the core gives back', async () => {
		const daemon = await open(managedLibrary(), [], {
			[EVERY_PAIRED]: (input: unknown) => managedLibrary({every_paired_device: (input as {role: 'viewer' | 'editor' | null}).role})
		});
		await waitFor(() => allByRole('switch').length, 'the switch');
		await click(everyPaired());
		await waitFor(() => everyPaired().getAttribute('aria-checked') === 'true', 'the switch');
		await pick(roleSelect('What every paired device may do'), 'editor');
		await click(everyPaired());
		await waitFor(() => everyPaired().getAttribute('aria-checked') === 'false', 'the switch to be off');
		expect(daemon.callsTo(EVERY_PAIRED)).toEqual([
			{library_id: 'library-1', role: 'viewer'},
			{library_id: 'library-1', role: 'editor'},
			{library_id: 'library-1', role: null}
		]);
	});

	test('a refused switch stays as it was', async () => {
		await open(managedLibrary(), [], {
			[EVERY_PAIRED]: () => {
				throw new Error('Internal error: The key store does not answer');
			}
		});
		await waitFor(() => allByRole('switch').length, 'the switch');
		await click(everyPaired());
		await waitForText('That did not work: Internal error: The key store does not answer');
		expect(everyPaired().getAttribute('aria-checked')).toBe('false');
	});

	test('a new role keeps "everything" for later libraries', async () => {
		const daemon = await open(managedLibrary(), [deviceAccess({choice: {everything: 'editor'}, libraries: [editor]})], {
			[MANAGE]: managedLibrary({devices: [thisDevice, libraryDevice({role: 'viewer'})]})
		});
		await waitFor(() => document.querySelector('select'), 'the devices');
		await pick(roleSelect('What Phone may do'), 'viewer');
		await waitFor(() => roleSelect('What Phone may do').value === 'viewer', 'the new role');
		expect(daemon.callsTo(MANAGE)).toEqual([{library_id: 'library-1', devices: [{device_id: 'phone', role: 'viewer'}], all: false}]);
		expect(daemon.callsTo(SET_DEVICE)).toEqual([]);
	});

	test('taking a library away from a device with "everything" says what else changes', async () => {
		const daemon = await open(managedLibrary(), [deviceAccess({choice: {everything: 'editor'}, libraries: [editor, deviceLibrary({library_id: 'work', role: 'editor', given: 'editor'})]})], {
			[SET_DEVICE]: {access: deviceAccess({choice: 'chosen'}), unchanged: []}
		});
		await waitFor(() => document.querySelector('select'), 'the devices');
		await pick(roleSelect('What Phone may do'), '');
		await waitForText('Phone had “Everything”. It has “Only what I choose” now');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([
			{device_id: 'phone', choice: {type: 'libraries', libraries: [{library_id: 'work', role: 'editor'}]}}
		]);
	});

	test('a role that every paired device has is not called "No access", and a smaller answer says why it stays', async () => {
		const library = managedLibrary({every_paired_device: 'editor', devices: [thisDevice, libraryDevice({role: 'viewer'})]});
		const known = deviceAccess({choice: 'chosen', libraries: [deviceLibrary({role: 'editor', given: 'viewer', every_paired_device: 'editor'})]});
		await open(library, [known], {
			[SET_DEVICE]: {
				access: known,
				unchanged: [{library_id: 'library-1', library_name: 'Photos', cause: {type: 'every_paired_device', role: 'editor'}, reason: 'English'}]
			}
		});
		await waitForText('Can edit, like every paired device');
		expect(roleSelect('What Phone may do').options[0]!.textContent).toBe('Like every paired device');
		await pick(roleSelect('What Phone may do'), '');
		await waitForText('“Photos”: every paired device has “Can edit” there.');
	});

	test('a device that has access and did not join yet can be changed too', async () => {
		const daemon = await open(
			managedLibrary({devices: [thisDevice, libraryDevice({device_id: null, name: 'Tablet', kind: null, joined_at: null, paired: false, role: 'viewer'})]}),
			[deviceAccess({device_id: 'tablet', device_name: 'Tablet', choice: 'chosen', libraries: [deviceLibrary({role: 'viewer', given: 'viewer'})]})],
			{[SET_DEVICE]: {access: deviceAccess({device_id: 'tablet'}), unchanged: []}}
		);
		await waitForText('Has access and did not open the library yet');
		await pick(roleSelect('What Tablet may do'), 'editor');
		await waitFor(() => daemon.callsTo(SET_DEVICE).length, 'the change');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([
			{device_id: 'tablet', choice: {type: 'libraries', libraries: [{library_id: 'library-1', role: 'editor'}]}}
		]);
	});

	test('a device that is not paired here shows its role and the way out', async () => {
		await open(managedLibrary({devices: [thisDevice, libraryDevice({paired: false, name: 'Old PC', role: null})]}), []);
		await waitForText('Not paired with this computer. Pair it first to change its access.');
		expect(page()).toContain('No access');
		expect(document.querySelectorAll('select')).toHaveLength(0);
		await click(button('Pair it'));
		await waitForText('Device Pairing');
	});

	test('"nothing" on this computer is said next to the role of the library', async () => {
		await open(libraryAccess({manager_name: 'Server', devices: [thisDevice, libraryDevice({role: 'editor'})]}), [
			deviceAccess({choice: 'nothing', libraries: [deviceLibrary({can_change: false, given: 'editor'})]})
		]);
		await waitForText('You chose “Nothing, only Wingdrop” for it on this computer');
	});

	test('changes on another device show without a reload', async () => {
		const daemon = await open(managedLibrary());
		await waitFor(() => document.querySelector('select'), 'the devices');
		daemon.answer(LIBRARY, managedLibrary({devices: [thisDevice, libraryDevice({role: 'viewer'})]}));
		await run(() => daemon.emit({AccessChanged: {library_id: 'library-1', device_id: null}}));
		await waitFor(() => roleSelect('What Phone may do').value === 'viewer', 'the new role');
	});

	test('an older core needs an update, and a failed request can be repeated', async () => {
		await open(unknownMethod('query:access.library'));
		await waitForText('This window is connected to an older WingDrive.');
		cleanup();
		const daemon = await open(() => {
			throw new Error('Failed to fetch');
		});
		await waitForText('Check that WingDrive is running');
		daemon.answer(LIBRARY, managedLibrary());
		await click(button('Try again'));
		await waitForText('Only this computer changes who may use the library.');
	});

	test('in Portuguese', async () => {
		await open(managedLibrary(), undefined, {}, 'paired_devices', 'pt');
		await waitForText('Quem pode usar esta biblioteca');
		expect(page()).toContain('Todos os dispositivos pareados');
		expect(page()).toContain('Gerencia esta biblioteca');
		expect(page()).toContain('Celular · Tem a biblioteca desde');
	});
});
