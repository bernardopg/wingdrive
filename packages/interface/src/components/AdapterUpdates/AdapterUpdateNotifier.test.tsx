import {afterEach, expect, test} from 'bun:test';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';

import {act, cleanup, fakeDaemon, fakePlatform, mount, waitFor} from '../../__tests__/harness';
import type {DesktopNotificationRequest} from '../JobManager/jobNotification';

const {AdapterUpdateNotifier} = await import('./AdapterUpdateNotifier');

afterEach(cleanup);

function listing(updates: number) {
	return {sequence: 3, isolation: 'none', generated_at: null, adapters: [], updates};
}

test('notifies once per event, refreshes the badges and keeps the tray entry in step', async () => {
	let pending = 2;
	const daemon = fakeDaemon({'query:adapters.store.list': () => listing(pending)});
	const shown: DesktopNotificationRequest[] = [];
	const tray: (string | null)[] = [];
	const platform = fakePlatform({
		showDesktopNotification: async (request) => void shown.push(request),
		setTrayUpdates: async (label) => void tray.push(label)
	});
	const queryClient = new QueryClient();
	await mount(<AdapterUpdateNotifier />, {
		daemon,
		platform,
		wrap: (child) => <QueryClientProvider client={queryClient}>{child}</QueryClientProvider>
	});
	await waitFor(() => tray.at(-1) === '2 adapter updates');

	pending = 0;
	await act(async () => {
		daemon.fire('wingdrive-event', {
			AdapterUpdatesAvailable: {
				updates: [{id: 'notes', name: 'Notes', installed: '1.0.0', available: '1.1.0', security: false, needs_consent: true}],
				installed: []
			}
		});
	});
	await waitFor(() => shown.length === 1);
	expect(shown[0]!.title).toBe('An adapter update is available');
	expect(shown[0]!.body).toContain('Notes 1.1.0');
	expect(shown[0]!.body).toContain('Sources > Adapters');
	// The listing behind the badges is fetched again; with nothing pending the tray entry goes.
	await waitFor(() => tray.length > 1 && tray.at(-1) === null);

	// Other events and empty announcements show nothing.
	await act(async () => {
		daemon.fire('wingdrive-event', {JobProgress: {}});
		daemon.fire('wingdrive-event', {AdapterUpdatesAvailable: {updates: [], installed: []}});
	});
	expect(shown).toHaveLength(1);
});

test('works on hosts without notifications or a tray', async () => {
	const daemon = fakeDaemon({'query:adapters.store.list': listing(1)});
	const queryClient = new QueryClient();
	await mount(<AdapterUpdateNotifier />, {
		daemon,
		wrap: (child) => <QueryClientProvider client={queryClient}>{child}</QueryClientProvider>
	});
	await act(async () => {
		daemon.fire('wingdrive-event', {
			AdapterUpdatesAvailable: {updates: [], installed: [{id: 'notes', name: 'Notes', installed: '1.0.0', available: '1.1.0', security: false, needs_consent: false}]}
		});
	});
});
