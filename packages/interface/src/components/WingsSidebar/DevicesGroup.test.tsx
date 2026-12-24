import {afterEach, expect, test} from 'bun:test';

import {mountExplorer} from '../../__tests__/explorerHarness';
import {deviceFixture} from '../../__tests__/fixtures';
import {button, cleanup, click, fakeDaemon, waitFor, waitForText} from '../../__tests__/harness';

const {Dialogs} = await import('@wingdrive/primitives');
const {DevicesGroup} = await import('./DevicesGroup');

afterEach(cleanup);

const remote = (name: string, isConnected: boolean) =>
	deviceFixture({id: name, name, is_current: false, is_paired: true, is_connected: isConnected});

const stored = (id: string, knownThere: boolean) => ({
	id,
	name: id,
	deviceType: 'Laptop',
	osVersion: 'linux',
	appVersion: '3.17.0',
	isConnected: true,
	knownThere,
	health: knownThere ? {severity: 'ok', reasons: []} : {severity: 'error', reasons: ['not_paired_there']},
	lastSeen: '2026-12-24T08:00:00Z'
});

function sidebar(devices: unknown[], pairings: unknown = {devices: [], unpairedCallers: [], total: 0, connected: 0}) {
	const daemon = fakeDaemon({
		'query:devices.list': devices,
		'query:network.devices.list': pairings,
		'query:network.wingdrop.peers': [],
		'query:jobs.list': {jobs: []},
		'query:locations.list': {locations: []},
		'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}}
	});
	return mountExplorer(
		<>
			<DevicesGroup groupId="devices" isCollapsed={false} onToggle={() => {}} />
			<Dialogs />
		</>,
		{daemon, path: null}
	);
}

test('marks the device that has no record of the pairing, and no other one', async () => {
	const view = await sidebar([deviceFixture(), remote('Desk', true), remote('Phone', true), remote('Server', false)], {
		devices: [stored('Desk', true), stored('Phone', false)],
		unpairedCallers: [],
		total: 2,
		connected: 2
	});
	await waitForText('Phone');
	const marks = () => [...view.host.querySelectorAll('svg[aria-label]')].map(mark => mark.getAttribute('aria-label'));
	await waitFor(() => marks().includes('Pair again'), 'the mark on the phone');
	expect(marks()).toEqual(['Connected', 'Pair again', 'Offline']);
});

test('lists a device that still believes in a pairing, and offers to pair again', async () => {
	const view = await sidebar([deviceFixture()], {
		devices: [],
		unpairedCallers: [{name: 'Old phone', nodeId: 'node-1', lastSeen: '2026-12-24T08:00:00Z'}],
		total: 0,
		connected: 0
	});
	await waitForText('Old phone');
	await click(button(/^Old phone/));
	await waitForText('Pair Old phone again');
	expect(view.text()).toContain('This device has no record of its pairing with Old phone.');
});
