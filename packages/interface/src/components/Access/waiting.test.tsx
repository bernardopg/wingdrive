import {afterEach, describe, expect, test} from 'bun:test';
import {allByRole, button, cleanup, click, fakeDaemon, fakePlatform, mount, run, settle, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {
	accessRequest,
	ANSWER,
	deviceAccess,
	deviceLibrary,
	DEVICES,
	LIBRARY,
	libraryAccess,
	libraryDevice,
	managedLibrary,
	managerQuestion,
	pairedDevices,
	REQUESTS,
	SET_DEVICE,
	thisDevice,
	unknownMethod
} from '../../__tests__/accessFixtures';
import type {AccessRequest, DeviceAccess, LibraryAccess} from '@wingdrive/ts-client';

const {Dialogs, dialogManager, Toaster} = await import('@wingdrive/primitives');
const {PairingModal} = await import('../modals/PairingModal');
const {confirmDialog} = await import('../modals/ConfirmDialog');
const {seenQuestions} = await import('./questionQueue');
const {AccessQuestions, WaitingEntry} = await import('./waiting');

afterEach(() => {
	cleanup();
	seenQuestions.reset();
});

const page = () => document.body.textContent ?? '';
const dialogs = () => [...document.querySelectorAll('[role=dialog]')].map((dialog) => dialog.querySelector('h2')?.textContent);
const INCOMING = 'query:network.wingdrop.incoming';

interface State {
	requests: AccessRequest[];
	devices: DeviceAccess[];
	library: LibraryAccess;
}

async function open(
	{requests = [], devices = [], library = managedLibrary()}: Partial<State> = {},
	answers: Record<string, Answer> = {},
	extra: React.ReactNode = null
) {
	const state: State = {requests, devices, library};
	const daemon = fakeDaemon({
		'query:libraries.list': [{id: 'library-1', name: 'Photos'}],
		'query:network.devices.list': pairedDevices(),
		'query:network.pair.status': {sessions: []},
		[REQUESTS]: () => state.requests,
		[DEVICES]: () => state.devices,
		[LIBRARY]: () => state.library,
		[INCOMING]: [],
		[ANSWER]: (input: unknown) => {
			const {request_id} = input as {request_id: string};
			const request = state.requests.find(({id}) => id === request_id);
			state.requests = state.requests.filter(({id}) => id !== request_id);
			return request;
		},
		...answers
	});
	await mount(
		<>
			<AccessQuestions />
			<WaitingEntry />
			{extra}
			<Dialogs />
			<Toaster />
		</>,
		{daemon, platform: fakePlatform({platform: 'web'})}
	);
	await settle();
	return {daemon, state};
}

const second = accessRequest({
	id: 'request-2',
	device_name: 'Tablet',
	at: '2026-12-29T11:00:00Z',
	question: {type: 'library', library_id: 'music', library_name: 'Music'}
});

describe('questions that come by themselves', () => {
	test('two wait one after the other', async () => {
		await open({requests: [second, accessRequest()]});
		await waitForText('Server wants to manage “Photos”');
		await settle(5);
		expect(dialogs()).toEqual(['Server wants to manage “Photos”']);
		await click(button('Refuse'));
		await waitFor(() => dialogs()[0] === 'Tablet wants to put a copy of “Music” here', 'the second question');
		expect(dialogs()).toHaveLength(1);
	});

	test('one that was closed does not come back, and its entry stays', async () => {
		const {daemon} = await open({requests: [accessRequest()]});
		await waitForText('Server wants to manage “Photos”');
		await click(button('Not now'));
		await waitFor(() => dialogManager.getComponents().length === 0, 'the question to close');
		await run(() => daemon.emit({AccessChanged: {library_id: null, device_id: 'server'}}));
		await settle(5);
		expect(dialogs()).toEqual([]);
		await click(button('Waiting for your answer: 1 question'));
		await waitForText('Server wants to manage “Photos”');
	});

	test('a question arrives with its event', async () => {
		const {daemon, state} = await open();
		expect(allByRole('button', /Waiting for your answer/)).toHaveLength(0);
		state.requests = [accessRequest()];
		await run(() => daemon.emit({AccessRequested: {request: accessRequest()}}));
		await waitForText('Server wants to manage “Photos”');
	});

	test('no question covers a Wingdrop that waits for an answer', async () => {
		const {daemon} = await open({requests: [accessRequest()]}, {
			[INCOMING]: [{offer: {id: 'drop'}, state: 'pending', received_bytes: 0}]
		});
		await settle(5);
		expect(dialogs()).toEqual([]);
		expect(button('Waiting for your answer: 1 question')).toBeDefined();
		daemon.answer(INCOMING, [{offer: {id: 'drop'}, state: 'declined', received_bytes: 0}]);
		await run(() => daemon.emit({WingdropUpdated: {drop_id: 'drop', status: {status: 'declined'}}}));
		await waitForText('Server wants to manage “Photos”');
	});

	test('no question covers another dialog', async () => {
		const {daemon, state} = await open();
		await run(() => {
			void confirmDialog({title: 'Delete?', body: 'Sure?', confirmLabel: 'Delete'});
		});
		state.requests = [accessRequest()];
		await run(() => daemon.emit({AccessRequested: {request: accessRequest()}}));
		await settle(5);
		expect(dialogs()).toEqual(['Delete?']);
		await click(button('Cancel'));
		await waitFor(() => dialogs().includes('Server wants to manage “Photos”'), 'the question after the dialog');
	});

	test('no question covers a pairing', async () => {
		await open({requests: [accessRequest()]}, {}, <PairingModal isOpen onClose={() => {}} />);
		await settle(5);
		expect(dialogs()).toEqual(['Device Pairing']);
	});

	test('a device that asks is asked about, and one that is quiet is not', async () => {
		const {daemon, state} = await open({devices: [deviceAccess()]});
		// The note about devices without access comes first, once.
		await waitForText('These devices see none of your libraries');
		await click(button('Not now'));
		await waitFor(() => dialogManager.getComponents().length === 0, 'the note to close');
		state.requests = [accessRequest({id: 'look', device_id: 'phone', device_name: 'Phone', question: {type: 'look'}})];
		await run(() => daemon.emit({AccessRequested: {request: state.requests[0]}}));
		await waitForText('Phone asked for your libraries.');
		expect(dialogs()).toEqual(['What may this device see?']);
	});

	test('the library of the update is asked about once, also after a restart', async () => {
		await open({library: libraryAccess()});
		await waitForText('Who manages “Photos”?');
		cleanup();
		await open({library: libraryAccess()});
		await settle(5);
		expect(dialogs()).toEqual([]);
		expect(button('Waiting for your answer: 1 question')).toBeDefined();
	});
});

describe('the note about devices that lost their access', () => {
	const devices = [
		deviceAccess(),
		deviceAccess({device_id: 'tablet', device_name: 'Tablet'}),
		deviceAccess({device_id: 'server', device_name: 'Server', choice: 'nothing'}),
		deviceAccess({device_id: 'pc', device_name: 'Old PC', libraries: [deviceLibrary({role: 'viewer'})]})
	];
	const listed = () => [...document.querySelectorAll('[role=dialog] li')].map((item) => item.textContent);

	test('names them once, and opens the choice', async () => {
		await open({devices}, {
			[SET_DEVICE]: {access: deviceAccess({choice: 'nothing'}), unchanged: []}
		});
		await waitForText('These devices see none of your libraries');
		expect(listed()).toEqual(['Phone', 'Tablet']);
		await click(button('Choose now'));
		await waitForText('Nothing changes until you answer.');
		await click(button(/^What may Phone see\?/));
		await waitFor(() => dialogs().includes('What may this device see?'), 'the choice');
		cleanup();
		await open({devices});
		await settle(5);
		expect(dialogs()).toEqual([]);
	});

	test('leaves out a device that waits in the list of its library', async () => {
		await open({devices: [devices[0]!], library: libraryAccess()});
		await waitForText('Who manages “Photos”?');
		await click(button('Not now'));
		await waitFor(() => dialogManager.getComponents().length === 0, 'the question to close');
		await settle(5);
		expect(dialogs()).toEqual([]);
		expect(button('Waiting for your answer: 1 question')).toBeDefined();
	});
});

describe('the lasting entry', () => {
	test('is not there while nothing waits', async () => {
		await open();
		expect(page()).toBe('');
	});

	test('an older core has no questions and shows no error', async () => {
		await open({}, {
			[REQUESTS]: unknownMethod('query:access.requests'),
			[DEVICES]: unknownMethod('query:access.devices'),
			[LIBRARY]: unknownMethod('query:access.library')
		});
		expect(page()).toBe('');
	});

	test('lists several questions, and one that is answered leaves the list', async () => {
		// Closing the first dialog can open the next one before click() returns.
		seenQuestions.add('setup:library-1', 'request:request-2', 'device:tablet');
		const {daemon, state} = await open({
			requests: [accessRequest({question: managerQuestion({library_id: 'other', library_name: 'Films'})}), second],
			library: libraryAccess({devices: [thisDevice, libraryDevice()]}),
			devices: [deviceAccess({device_id: 'tablet', device_name: 'Tablet'})]
		});
		await waitForText('Server wants to manage “Films”');
		await click(button('Not now'));
		await waitFor(() => dialogManager.getComponents().length === 0, 'the question to close');
		await click(button('Waiting for your answer: 4 questions'));
		const items = () => [...document.querySelectorAll('[role=dialog] li')].map((item) => item.textContent);
		await waitFor(() => items().length === 4, 'the list');
		expect(items()).toEqual([
			'Server wants to manage “Films”',
			'Who manages “Photos”?It is on several devices and does not synchronize until you choose.',
			'Tablet wants to put a copy of “Music” here',
			'What may Tablet see?It has no access until you choose.'
		]);
		state.requests = [];
		state.library = managedLibrary();
		state.devices = [];
		await run(() => daemon.emit({AccessChanged: {library_id: 'library-1', device_id: null}}));
		await waitForText('Nothing waits for you.');
		expect(allByRole('button', /Waiting for your answer/)).toHaveLength(0);
	});
});
