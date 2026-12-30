import {
	allByRole,
	button,
	captureMenus,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	mount,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {deviceAccess, DEVICES} from '../../__tests__/accessFixtures';
import {deviceFixture} from '../../__tests__/fixtures';
import {afterEach, describe, expect, test} from 'bun:test';
import type {Device} from '@wingdrive/ts-client';

const {Dialogs, Toaster} = await import('@wingdrive/primitives');
const {DeviceMenuButton} = await import('./DeviceMenuButton');
const {useDeviceActions} = await import('./useDeviceActions');

const REVOKE = 'action:network.device.revoke.input';
const SEND = 'action:network.wingdrop.send.input';

const browsed: string[] = [];
afterEach(() => {
	browsed.length = 0;
	cleanup();
});

function Row({device}: {device: Device}) {
	const actions = useDeviceActions({onBrowse: ({id}) => browsed.push(id)});
	return (
		<>
			<DeviceMenuButton name={device.name} onClick={actions.onMenuButton(device)} />
			<Dialogs />
			<Toaster />
		</>
	);
}

async function openMenu(overrides: Partial<Device> = {}, answers: Record<string, Answer> = {}, autoAccept = false) {
	const device = deviceFixture({
		id: 'phone',
		name: 'Phone',
		is_current: false,
		is_paired: true,
		is_connected: true,
		...overrides
	});
	const daemon = fakeDaemon({
		'query:devices.list': [device],
		'query:network.wingdrop.peers': [
			{device_id: 'phone', device_name: 'Phone', is_connected: true, auto_accept: autoAccept, auto_accept_since: null}
		],
		'query:network.devices.list': {devices: [], unpairedCallers: [], total: 0, connected: 0},
		'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}},
		'action:network.wingdrop.trust.input': {},
		[REVOKE]: {revoked: true, peer_notified: true},
		[SEND]: {id: 'job-1'},
		...answers
	});
	const menus = captureMenus();
	await mount(<Row device={device} />, {
		daemon,
		platform: fakePlatform({openFilePickerDialog: async () => ['/home/user/a.pdf', '/home/user/b.pdf']})
	});
	await click(button('Actions for Phone'));
	return {daemon, menus};
}

describe('device actions', () => {
	test('offers what a connected paired device can do', async () => {
		const {menus} = await openMenu();
		expect(menus.labels()).toEqual([
			'Connected',
			'---',
			'Send files with Wingdrop…',
			'Browse files',
			'What may this device see?',
			'Accept its files automatically…',
			'Wingdrop settings…',
			'---',
			'Unpair Device',
			'Remove Device Completely'
		]);
	});

	test('shows the files of the device', async () => {
		const {menus} = await openMenu();
		await menus.choose('Browse files');
		expect(browsed).toEqual(['phone']);
	});

	test('opens the page that says what the device may see, and the button gets the focus back', async () => {
		const {menus} = await openMenu({}, {[DEVICES]: [deviceAccess()]});
		await menus.choose('What may this device see?');
		await waitForText('Choose what Phone may see on this computer.');
		await click(button('Not now'));
		await waitFor(() => !document.querySelector('[role=dialog]'), 'the page to close');
		await waitFor(() => document.activeElement?.getAttribute('aria-label') === 'Actions for Phone', 'the focus on the button');
	});

	test('sends the picked files', async () => {
		const {daemon, menus} = await openMenu();
		await menus.choose('Send files with Wingdrop…');
		await waitFor(() => daemon.callsTo(SEND).length, 'the offer');
		expect(daemon.callsTo(SEND)).toEqual([
			{
				device_id: 'phone',
				paths: ['/home/user/a.pdf', '/home/user/b.pdf'].map((path) => ({Physical: {device_slug: 'local', path}}))
			}
		]);
		await waitForText('Waiting for Phone to accept…');
	});

	test('disables sending to a device that is offline', async () => {
		const {menus} = await openMenu({is_connected: false});
		expect(menus.item('Send files with Wingdrop (offline)').disabled).toBe(true);
	});

	test('a device that is only in the library can be browsed and removed', async () => {
		const {menus} = await openMenu({is_paired: false}, {'query:network.wingdrop.peers': []});
		expect(menus.labels()).toEqual(['Connected', '---', 'Browse files', '---', 'Remove Device Completely']);
	});

	test('a device that lost the pairing can only be paired again or removed', async () => {
		const {menus} = await openMenu({}, {
			'query:network.devices.list': {devices: [
				{id: 'phone', name: 'Phone', isConnected: true, health: {severity: 'error', reasons: ['not_paired_there']}}
			]}
		});
		expect(menus.labels()).toEqual([
			'Pair again',
			'---',
			'Pair Again…',
			'Browse files',
			'Wingdrop settings…',
			'---',
			'Unpair Device',
			'Remove Device Completely'
		]);
		await menus.choose('Pair Again…');
		await waitForText('Pair Phone again');
		await waitForText('Phone has no record of its pairing with this device.');
	});

	test('revokes trust without a question', async () => {
		const {daemon, menus} = await openMenu({}, {}, true);
		await menus.choose('Ask before accepting its files');
		expect(daemon.callsTo('action:network.wingdrop.trust.input')).toEqual([{device_id: 'phone', auto_accept: false}]);
	});

	test('unpairs only after a confirmation', async () => {
		const {daemon, menus} = await openMenu({}, {[REVOKE]: {revoked: true, peer_notified: false}});
		await menus.choose('Unpair Device');
		await waitForText('Unpair Phone?');
		await click(button('Cancel'));
		expect(daemon.callsTo(REVOKE)).toEqual([]);

		await menus.choose('Unpair Device');
		await click(await waitFor(() => allByRole('button', 'Unpair Device')[0]));
		await waitForText('Phone could not be told');
		expect(daemon.callsTo(REVOKE)).toEqual([{device_id: 'phone', remove_from_library: false}]);
	});

	test('shows why a device could not be removed', async () => {
		const {daemon, menus} = await openMenu({}, {
			[REVOKE]: () => {
				throw new Error('database is locked');
			}
		});
		await menus.choose('Remove Device Completely');
		await click(await waitFor(() => allByRole('button', 'Remove Device Completely')[0]));
		await waitForText('Could not remove Phone: database is locked');
		expect(daemon.callsTo(REVOKE)).toEqual([{device_id: 'phone', remove_from_library: true}]);
	});
});
