import {afterEach, describe, expect, test} from 'bun:test';
import {cleanup, fakeDaemon, mount, run, waitFor} from '../../__tests__/harness';
import type {Event, GetSyncActivityOutput} from '@wingdrive/ts-client';

const {useSyncMonitor} = await import('./hooks/useSyncMonitor');

afterEach(cleanup);

const activity = (overrides: Partial<GetSyncActivityOutput> = {}) =>
	({
		currentState: 'Ready',
		peers: [{deviceId: 'phone', deviceName: 'Phone', isOnline: false, lastSeen: '2026-12-29T10:00:00Z', entriesReceived: 0, bytesReceived: 0, bytesSent: 0}],
		errorCount: 0,
		...overrides
	}) as unknown as GetSyncActivityOutput;

let monitor: ReturnType<typeof useSyncMonitor>;
function Probe() {
	monitor = useSyncMonitor();
	return null;
}

async function open() {
	const daemon = fakeDaemon({'query:sync.activity': activity()});
	await mount(<Probe />, {daemon});
	await waitFor(() => monitor.currentState === 'Ready', 'the first state');
	return daemon;
}

const base = {library_id: 'library-1', timestamp: '2026-12-29T11:00:00Z'};
const state = (new_state: string): Event => ({SyncStateChanged: {...base, previous_state: 'Ready', new_state}});

describe('sync monitor', () => {
	test('shows the activity that the daemon reports', async () => {
		const daemon = await open();
		const events: Event[] = [
			state('Backfilling { peer: 1f2e, progress: 40 }'),
			{SyncActivity: {...base, peer_device_id: 'phone', activity_type: {type: 'ChangesReceived', data: {changes: 3}}, count: 3}},
			{SyncActivity: {...base, peer_device_id: 'phone', activity_type: {type: 'CatchUpCompleted'}, count: 0}},
			{SyncConnectionChanged: {...base, peer_device_id: 'phone', peer_name: 'Phone', connected: true}},
			{SyncError: {...base, peer_device_id: null, error_type: 'apply', message: 'Row refused'}}
		];
		await run(() => events.forEach((event) => daemon.emit(event)));
		expect(monitor.currentState).toBe('Backfilling');
		expect(monitor.recentActivity.map(({eventType, description}) => [eventType, description])).toEqual([
			['error', 'Row refused'],
			['connection', 'Phone connected'],
			['backfill', 'Catch-up completed'],
			['received', 'Received 3 changes']
		]);
		expect(monitor.peers[0]!.isOnline).toBe(true);
		expect(monitor.hasActivity).toBe(true);
		expect(monitor.errorCount).toBe(1);
	});

	test('leaves out other libraries', async () => {
		const daemon = await open();
		await run(() => daemon.emit({SyncStateChanged: {...base, library_id: 'other', previous_state: 'Ready', new_state: 'Paused'}}));
		expect(monitor.currentState).toBe('Ready');
	});

	test('returns to the state of the core when the event that changed it back was lost', async () => {
		const daemon = await open();
		await run(() => daemon.emit(state('CatchingUp { buffered_count: 2 }')));
		expect(monitor.currentState).toBe('CatchingUp');
		// The answer equals the first one.
		await run(() => daemon.emit('Refresh'));
		await waitFor(() => monitor.currentState === 'Ready', 'the state of the core');
	});
});
