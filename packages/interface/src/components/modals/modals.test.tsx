import {afterEach, describe, expect, mock, test} from 'bun:test';
import {
	allByRole,
	button,
	byText,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	mount,
	openDialog,
	run,
	type,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {LIBRARY, libraryAccess, libraryDevice, managedLibrary, thisDevice} from '../../__tests__/accessFixtures';
import {libraryFixture} from '../../__tests__/fixtures';
import type {Platform} from '../../contexts/PlatformContext';

const {Dialogs, Toaster, TooltipProvider} = await import('@wingdrive/primitives');
const {useCreateLibraryDialog} = await import('./CreateLibraryModal');
const {useSyncSetupDialog} = await import('./SyncSetupModal');
const {PairingModal} = await import('./PairingModal');

afterEach(cleanup);

const shell = (
	<TooltipProvider>
		<Dialogs />
		<Toaster />
	</TooltipProvider>
);

const input = (name: string) => document.body.querySelector<HTMLInputElement>(`input[name="${name}"]`)!;

describe('create library', () => {
	async function open(answers: Record<string, Answer>, platform: Partial<Platform> = {}, onCreated?: (id: string) => void) {
		const daemon = fakeDaemon(answers);
		await mount(shell, {daemon, platform: fakePlatform(platform)});
		await openDialog(() => useCreateLibraryDialog(onCreated));
		return daemon;
	}

	test('encryption requires matching passwords and sends only the password', async () => {
		const daemon = await open({'action:libraries.create.input': {library_id: 'locked'}});
		await type(input('name'), 'Locked');
		await click(input('encrypt'));
		expect(input('password').type).toBe('password');
		await type(input('password'), 'test-only');
		await click(button('Create Library'));
		await waitForText('Passwords do not match');
		expect(daemon.callsTo('action:libraries.create.input')).toEqual([]);
		await type(input('confirmation'), 'test-only');
		await click(button('Create Library'));
		await waitFor(() => daemon.callsTo('action:libraries.create.input').length === 1, 'protected create');
		expect(daemon.callsTo('action:libraries.create.input')).toEqual([{name: 'Locked', path: null, password: 'test-only'}]);
	});

	test('opening a protected folder uses the open action and switches libraries', async () => {
		const daemon = await open({'action:libraries.open.input': {library_id: 'reopened'}});
		await click(button('Open encrypted library'));
		await type(input('path'), '/tmp/Archive.winglibrary');
		await type(input('password'), 'test-only');
		await click(button('Open encrypted library'));
		await waitFor(() => daemon.client.getCurrentLibraryId() === 'reopened', 'protected open');
		expect(daemon.callsTo('action:libraries.open.input')).toEqual([{path: '/tmp/Archive.winglibrary', password: 'test-only'}]);
	});

	test('unlocking says when the owner has not chosen a sharing policy yet', async () => {
		const protection = {encrypted_at_rest: true, unlocked: true, sharing_policy: 'off', sharing_chosen: false};
		for (const [chosen, shown] of [[false, true], [true, false]]) {
			await open({'action:libraries.open.input': {library_id: 'reopened', name: 'Archive', protection: {...protection, sharing_chosen: chosen}}});
			await click(button('Open encrypted library'));
			await type(input('path'), '/tmp/Archive.winglibrary');
			await type(input('password'), 'test-only');
			await click(button('Open encrypted library'));
			if (shown) await waitForText('Archive shares nothing until you choose a sharing policy');
			else {
				await waitFor(() => !document.body.querySelector('[role=dialog]'), 'the dialog to close');
				expect(document.body.textContent).not.toContain('shares nothing until');
			}
			cleanup();
		}
	});

	test('web clients do not offer a library password prompt', async () => {
		await open({}, {platform: 'web'});
		expect(input('encrypt')).toBeNull();
		expect(document.body.textContent).not.toContain('Open encrypted library');
	});

	test('a blank name is refused before anything is sent', async () => {
		const daemon = await open({'action:libraries.create.input': {library_id: 'library-2'}});
		await type(input('name'), '   ');
		await click(button('Create Library'));
		expect(daemon.callsTo('action:libraries.create.input')).toEqual([]);
		expect(document.body.textContent).toContain('Create New Library');
	});

	test('creates the library with the trimmed name, switches to it and reports the id', async () => {
		const created = mock((_id: string) => {});
		const setCurrentLibraryId = mock(async (_id: string) => {});
		const daemon = await open(
			{'action:libraries.create.input': {library_id: 'library-2'}},
			{setCurrentLibraryId} as Partial<Platform>,
			created
		);
		await type(input('name'), '  Archive  ');
		await click(button('Create Library'));
		await waitFor(() => created.mock.calls.length === 1, 'the created callback');
		expect(daemon.callsTo('action:libraries.create.input')).toEqual([{name: 'Archive', path: null}]);
		expect(setCurrentLibraryId.mock.calls).toEqual([['library-2']]);
		expect(created.mock.calls).toEqual([['library-2']]);
	});

	test('closes also when the news about the new library was lost, before or after the answer', async () => {
		const closed = () => waitFor(() => !document.body.querySelector('[role=dialog]'), 'the dialog to close');
		const daemon = await open({'action:libraries.create.input': {library_id: 'library-2'}});
		await type(input('name'), 'Archive');
		await click(button('Create Library'));
		await waitForText('Library created');
		await run(() => daemon.emit('Refresh'));
		await closed();
		cleanup();
		const early = await open({
			'action:libraries.create.input': () => {
				early.emit('Refresh');
				return {library_id: 'library-2'};
			}
		});
		await type(input('name'), 'Archive');
		await click(button('Create Library'));
		await closed();
	});

	test('without a host method the client itself switches library', async () => {
		const daemon = await open({'action:libraries.create.input': {library_id: 'library-2'}});
		await type(input('name'), 'Archive');
		await click(button('Create Library'));
		await waitFor(() => daemon.client.getCurrentLibraryId() === 'library-2', 'the client to switch library');
	});

	test('the folder picker fills the location that is sent', async () => {
		const openDirectoryPickerDialog = mock(async () => '/mnt/big/libraries');
		const daemon = await open(
			{'action:libraries.create.input': {library_id: 'library-2'}},
			{openDirectoryPickerDialog} as Partial<Platform>
		);
		await type(input('name'), 'Archive');
		const browse = allByRole('button').find(element => !['Close', 'Create Library'].includes(element.textContent ?? ''))!;
		await click(browse);
		await click(button('Create Library'));
		await waitFor(() => daemon.callsTo('action:libraries.create.input').length === 1, 'the create request');
		expect(daemon.callsTo('action:libraries.create.input')).toEqual([{name: 'Archive', path: '/mnt/big/libraries'}]);
	});

	test('a refusal from the daemon is shown with its reason', async () => {
		await open({
			'action:libraries.create.input': () => {
				throw new Error('a library named Archive already exists');
			}
		});
		await type(input('name'), 'Archive');
		await click(button('Create Library'));
		await waitForText('a library named Archive already exists');
	});

	test('the dialog closes when the daemon announces the new library', async () => {
		const daemon = await open({'action:libraries.create.input': {library_id: 'library-2'}});
		await type(input('name'), 'Archive');
		await click(button('Create Library'));
		await waitFor(() => daemon.callsTo('action:libraries.create.input').length === 1, 'the create request');
		await waitForText('Library created');
		await run(() => daemon.emit({LibraryCreated: {id: 'library-2', name: 'Archive', path: '/x'}}));
		await waitFor(() => !document.body.querySelector('[role=dialog]'), 'the dialog to close');
	});
});

describe('pairing', () => {
	const idle = {'query:network.pair.status': {sessions: []}};

	test('generating shows the code to read out to the other device', async () => {
		const daemon = fakeDaemon({
			...idle,
			'action:network.pair.generate.input': {
				code: 'brave-lion-sunset',
				session_id: 'session-1',
				node_id: 'node-abc',
				qr_json: '{"v":1}',
				expires_at: '2026-03-01T12:05:00Z'
			}
		});
		const view = await mount(<PairingModal isOpen onClose={() => {}} />, {daemon});
		await click(button('Generate Pairing Code'));
		await waitForText('brave-lion-sunset');
		expect(daemon.callsTo('action:network.pair.generate.input')).toEqual([{}]);
		expect(view.text()).toContain('node-abc');
	});

	test('joining sends the typed code, and the node id only when given', async () => {
		const daemon = fakeDaemon({...idle, 'action:network.pair.join.input': {}});
		await mount(<PairingModal isOpen onClose={() => {}} mode="join" />, {daemon});
		const code = document.body.querySelector('textarea')!;
		const join = () => allByRole('button').find(element => /join|pair/i.test(element.textContent ?? '') && element.textContent !== 'Join with Code')!;

		await click(join());
		expect(daemon.callsTo('action:network.pair.join.input')).toEqual([]);

		await type(code, 'calm-river-stone');
		await click(join());
		await waitFor(() => daemon.callsTo('action:network.pair.join.input').length === 1, 'the join request');
		expect(daemon.callsTo('action:network.pair.join.input')).toEqual([{code: 'calm-river-stone', node_id: null}]);
	});

	test('closing cancels the session that is still open', async () => {
		const closed = mock(() => {});
		const daemon = fakeDaemon({
			'query:network.pair.status': {sessions: [{id: 'session-7', state: 'WaitingForConnection'}]},
			'action:network.pair.cancel.input': {}
		});
		await mount(<PairingModal isOpen onClose={closed} />, {daemon});
		await waitFor(() => daemon.callsTo('query:network.pair.status').length > 0, 'the status query');
		const close = allByRole('button').find(element => element.textContent === '')!;
		await click(close);
		expect(daemon.callsTo('action:network.pair.cancel.input')).toEqual([{session_id: 'session-7'}]);
		expect(closed).toHaveBeenCalledTimes(1);
	});

	test('renders nothing while closed', async () => {
		const view = await mount(<PairingModal isOpen={false} onClose={() => {}} />, {daemon: fakeDaemon(idle)});
		expect(view.host.textContent).toBe('');
	});
});

describe('sync setup', () => {
	const homelab = {
		id: 'device-homelab',
		name: 'Homelab',
		deviceType: 'Server',
		osVersion: 'Linux',
		appVersion: '3.9.0',
		isConnected: true,
		lastSeen: '2026-03-01T00:00:00Z'
	};
	const remoteLibrary = {
		id: 'library-remote',
		name: 'Family',
		description: null,
		createdAt: '2026-01-01T00:00:00Z',
		statistics: libraryFixture().statistics
	};
	const answers = (extra: Record<string, Answer> = {}) => ({
		'query:core.status': {
			device_info: {id: 'device-laptop', name: 'Work laptop'},
			libraries: [{id: 'library-1', name: 'Home'}]
		},
		'query:network.devices.list': {devices: [homelab]},
		'query:network.sync_setup.discover': {libraries: [remoteLibrary], deviceOnline: true, isOnline: true},
		'action:network.sync_setup.input': {},
		...extra
	});

	async function open(extra: Record<string, Answer> = {}) {
		const daemon = fakeDaemon(answers(extra));
		const view = await mount(shell, {daemon});
		await openDialog(() => useSyncSetupDialog());
		return {daemon, view};
	}

	test('with no paired device it says to pair one first', async () => {
		const {view} = await open({'query:network.devices.list': {devices: []}});
		await waitForText('No paired devices found');
		expect(view.text()).toContain('Pair a device first');
	});

	test('sharing this library with a paired device sends both ids and the library name', async () => {
		const {daemon} = await open();
		await waitForText('Homelab');
		await click(button(/^Homelab/));
		await waitForText('Share my library to this device');
		await click(byText('Share my library to this device').closest('button')!);
		await click(button('Confirm & Setup Sync'));
		await waitFor(() => daemon.callsTo('action:network.sync_setup.input').length === 1, 'the setup request');
		expect(daemon.callsTo('action:network.sync_setup.input')).toEqual([
			{
				localDeviceId: 'device-laptop',
				remoteDeviceId: 'device-homelab',
				localLibraryId: 'library-1',
				remoteLibraryId: null,
				action: {type: 'shareLocalLibrary', libraryName: 'Home'},
				leaderDeviceId: 'device-laptop'
			}
		]);
	});

	test('joining a library of the other device names that library', async () => {
		const {daemon} = await open();
		await waitForText('Homelab');
		await click(button(/^Homelab/));
		await waitForText('Family');
		await click(byText('Family').closest('button')!);
		await click(button('Confirm & Setup Sync'));
		await waitFor(() => daemon.callsTo('action:network.sync_setup.input').length === 1, 'the setup request');
		expect(daemon.callsTo('action:network.sync_setup.input')[0]).toMatchObject({
			remoteLibraryId: 'library-remote',
			action: {type: 'joinRemoteLibrary', remoteLibraryId: 'library-remote', remoteLibraryName: 'Family'}
		});
	});

	const share = async () => {
		await waitForText('Homelab');
		await click(button(/^Homelab/));
		await waitForText('Share my library to this device');
		await click(byText('Share my library to this device').closest('button')!);
	};
	const refuse = (reason: string): Answer => () => {
		throw new Error(reason);
	};

	test('sharing says that it gives "Can edit", and what the first share means', async () => {
		await open({[LIBRARY]: libraryAccess({devices: [thisDevice]})});
		await share();
		expect(document.body.textContent).toContain('What it may do:Can edit');
		expect(document.body.textContent).toContain('Homelab gets a copy of this library and “Can edit”');
		await waitForText('this computer starts to manage it');
		expect(document.body.textContent).toContain('nobody can change it');
	});

	test('a library that is managed already has no warning about it', async () => {
		await open({[LIBRARY]: managedLibrary()});
		await share();
		await waitForText('gets a copy of this library');
		expect(document.body.textContent).not.toContain('starts to manage it');
	});

	test('an open question on the other device is a wait and not a failure, and it ends by itself', async () => {
		const {daemon} = await open({
			[LIBRARY]: managedLibrary({devices: [thisDevice]}),
			'action:network.sync_setup.input': refuse('Internal error: Remote device failed to create library: Waiting for an answer on the other device')
		});
		await share();
		await click(button('Confirm & Setup Sync'));
		await waitForText('Waiting for an answer on Homelab');
		expect(document.body.textContent).toContain('Open WingDrive on Homelab and answer the question there.');
		expect(document.body.textContent).not.toContain('Sync setup failed');
		expect(document.querySelector('[role=alert]')).toBeNull();
		daemon.answer(LIBRARY, managedLibrary({devices: [thisDevice, libraryDevice({device_id: 'device-homelab', name: 'Homelab', role: 'editor'})]}));
		await run(() => daemon.emit({AccessChanged: {library_id: 'library-1', device_id: null}}));
		await waitForText('Sync setup complete!');
	});

	test('a device that takes nothing says where to change that', async () => {
		await open({'action:network.sync_setup.input': refuse('Internal error: Remote device failed to create library: Access denied')});
		await share();
		await click(button('Confirm & Setup Sync'));
		await waitForText('Homelab does not take a library from this device, or it is offline.');
		await click(button('Close'));
		await waitFor(() => !document.querySelector('[role=dialog]'), 'the dialog to close');
	});

	test('a library without a manager leads to the choice', async () => {
		await open({
			[LIBRARY]: libraryAccess(),
			'action:network.sync_setup.input': refuse("Permission denied for action 'access': This library is also on other devices and nobody manages it yet. Name this computer as its manager first, with `wing access manage`")
		});
		await share();
		await click(button('Confirm & Setup Sync'));
		await waitForText('First choose who manages it.');
		expect(document.body.textContent).not.toContain('wing access');
		await click(button('Choose who manages it'));
		await waitForText('Who manages “Photos”?');
	});

	test('any other failure keeps its reason', async () => {
		await open({'action:network.sync_setup.input': refuse('Internal error: disk full')});
		await share();
		await click(button('Confirm & Setup Sync'));
		await waitForText('Sync setup failed');
		expect(document.body.textContent).toContain('disk full');
	});

	test('a device that shows no library says what to do there', async () => {
		await open({'query:network.sync_setup.discover': {libraries: [], isOnline: true}});
		await waitForText('Homelab');
		await click(button(/^Homelab/));
		await waitForText('Homelab shows this device no library yet.');
		expect(document.body.textContent).toContain('choose there what this device may see');
	});

	test('back returns from the action list to the device list', async () => {
		const {view} = await open();
		await waitForText('Homelab');
		await click(button(/^Homelab/));
		await waitForText('Share my library to this device');
		await click(button('Back'));
		await waitForText('Select a paired device');
		expect(view.text()).not.toContain('Share my library to this device');
	});
});
