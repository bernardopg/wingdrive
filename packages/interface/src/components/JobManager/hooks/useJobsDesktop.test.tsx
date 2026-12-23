import {afterEach, beforeEach, expect, mock, test} from 'bun:test';
import {DEFAULT_NOTIFICATIONS, type NotificationSettings} from '@wingdrive/ts-client';

import {act, cleanup, fakeDaemon, fakePlatform, mount, waitFor} from '../../../__tests__/harness';
import type {DesktopNotificationRequest} from '../jobNotification';

const played: string[] = [];
const sound = (name: string) => () => void played.push(name);
mock.module('@wingdrive/assets/sounds', () => ({
	sounds: Object.fromEntries(
		['copy', 'startup', 'pairing', 'splat', 'splatTrigger', 'jobDone'].map((name) => [name, sound(name)])
	)
}));

const {useJobs} = await import('./useJobsDesktop');
const {useNotificationSettings} = await import('../../../hooks/useNotificationSettings');

const realNow = Date.now;
let clock = realNow();
beforeEach(() => {
	played.length = 0;
	// Past the pause between two sounds, which outlives a test.
	clock += 60_000;
	Date.now = () => clock + (performance.now() % 1000);
	document.hasFocus = () => false;
});
afterEach(async () => {
	Date.now = realNow;
	await cleanup();
});

function job(id: string, name: string, action_type?: string) {
	return {
		id,
		name,
		status: 'running',
		progress: 0,
		action_context: action_type ? {action_type, action_input: null, context: null} : null
	};
}

async function open(jobs: unknown[], notifications: NotificationSettings) {
	const shown: DesktopNotificationRequest[] = [];
	let current = notifications;
	let listed = 0;
	let applied: NotificationSettings | undefined;
	const daemon = fakeDaemon({
		'query:config.app.get': () => ({notifications: current}),
		'query:jobs.list': () => ({jobs})
	});
	function Probe() {
		listed = useJobs().jobs.length;
		applied = useNotificationSettings();
		return null;
	}
	await mount(<Probe />, {
		daemon,
		platform: fakePlatform({showDesktopNotification: async (request) => void shown.push(request)})
	});
	await waitFor(() => listed === jobs.length && daemon.callsTo('query:config.app.get').length > 0);
	return {
		shown,
		complete: (job_id: string, job_type: string) =>
			act(async () => daemon.emit({JobCompleted: {job_id, job_type, output: 'Success'}})),
		change: async (next: NotificationSettings) => {
			current = next;
			await act(async () => daemon.emit({ConfigChanged: {field: 'notifications_sounds', value: 'false'}}));
			await waitFor(() => applied?.sounds === next.sounds);
		}
	};
}

test('a rescan the daemon started ends in silence', async () => {
	const app = await open([job('auto-1', 'indexer')], DEFAULT_NOTIFICATIONS);
	await app.complete('auto-1', 'indexer');
	expect(played).toEqual([]);
	expect(app.shown).toEqual([]);
});

test('a copy that ends in the background notifies and plays its sound once', async () => {
	const app = await open([job('copy-1', 'file_copy', 'files.copy')], DEFAULT_NOTIFICATIONS);
	await app.complete('copy-1', 'file_copy');
	await app.complete('copy-1', 'file_copy');
	expect(played).toEqual(['copy']);
	expect(app.shown).toHaveLength(1);
	// WingDrive plays the sound, so the system must not add another.
	expect(app.shown[0]!.silent).toBe(true);
});

test('a switch changed in the settings window applies without a restart', async () => {
	const app = await open([job('copy-2', 'file_copy', 'files.copy')], DEFAULT_NOTIFICATIONS);
	await app.change({...DEFAULT_NOTIFICATIONS, sounds: false});
	await app.complete('copy-2', 'file_copy');
	expect(played).toEqual([]);
	expect(app.shown).toHaveLength(1);
});
