/** Sending to a paired device: what the row says from the offer to its end. */
import {
	allByRole,
	button,
	byText,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	fileFixture,
	mount,
	run,
	waitFor,
	waitForText
} from '../__tests__/harness';
import {deviceFixture} from '../__tests__/fixtures';
import {afterEach, describe, expect, test} from 'bun:test';

const {Dialogs} = await import('@wingdrive/primitives');
const {Wingdrop} = await import('./Wingdrop');

const SEND = 'action:network.wingdrop.send.input';
const phone = deviceFixture({id: 'phone', name: 'Phone', is_current: false, is_paired: true, is_connected: true});

const local = (path: string) => ({Physical: {device_slug: 'local', path}});
const idle = {
	'query:devices.list': [phone],
	'query:network.wingdrop.peers': [],
	'query:network.wingdrop.incoming': [],
	'query:network.wingdrop.outgoing': [],
	'query:network.devices.list': {devices: [], unpairedCallers: []},
	'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}}
};

afterEach(cleanup);

async function offerFile(language = 'en') {
	const daemon = fakeDaemon({
		'query:devices.list': [phone],
		'query:network.wingdrop.peers': [],
		'query:network.wingdrop.incoming': [],
		'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}},
		[SEND]: {id: 'job-1', job_name: 'wingdrop_send'},
		'action:jobs.cancel.input': {success: true}
	});
	await mount(<Wingdrop />, {
		daemon,
		language,
		platform: fakePlatform({openFilePickerDialog: async () => ['/home/user/photo.jpg']})
	});
	const target = await waitFor(() => allByRole('button', /Phone/)[0], 'the phone');
	await click(target);
	await waitFor(() => daemon.callsTo(SEND).length, 'the offer');
	return daemon;
}
const progress = (phase: string, value: number) => ({
	JobProgress: {job_id: 'job-1', job_type: 'wingdrop_send', device_id: 'x', progress: value, message: null, generic_progress: {phase}}
});

const nearby = {start: async () => {}, answer: async () => {}, copy: async () => {}, networks: async () => []};
const pressed = () => allByRole('button').find((tab) => tab.getAttribute('aria-pressed') === 'true')?.textContent;

describe('sending with Wingdrop', () => {
	test('opens on the paired devices when there are any', async () => {
		await mount(<Wingdrop />, {daemon: fakeDaemon(idle), platform: fakePlatform({nearby})});
		await waitFor(() => allByRole('button', /Phone/)[0], 'the phone');
		expect(pressed()).toBe('Paired');
		cleanup();
		await mount(<Wingdrop />, {daemon: fakeDaemon({...idle, 'query:devices.list': []}), platform: fakePlatform({nearby})});
		await waitForText('Send a file without pairing');
		expect(pressed()).toBe('Send');
	});

	test('waits for the other device instead of showing 0%', async () => {
		const daemon = await offerFile();
		await waitForText('Waiting for Phone to accept…');
		await run(() => daemon.emit(progress('Waiting', 0)));
		expect(document.body.textContent).not.toContain('0%');
		expect(allByRole('progressbar')).toEqual([]);

		await run(() => daemon.emit(progress('Sending', 0.42)));
		await waitForText('Sending… 42%');
		expect(allByRole('progressbar', 'Sending to Phone')[0]!.getAttribute('aria-valuenow')).toBe('42');

		await run(() => daemon.emit({JobCompleted: {job_id: 'job-1', job_type: 'wingdrop_send', output: 'Success'}}));
		await waitForText('Delivered');
	});

	test('says why it failed', async () => {
		const daemon = await offerFile();
		await run(() =>
			daemon.emit({JobFailed: {job_id: 'job-1', error: 'Error in job execution: Phone declined the files'}})
		);
		await waitForText('Phone declined the files');
		expect(document.body.textContent).not.toContain('Error in job execution');
	});

	test('can be cancelled while it waits', async () => {
		const daemon = await offerFile();
		await waitForText('Waiting for Phone to accept…');
		await click(button('Cancel sending to Phone'));
		expect(daemon.callsTo('action:jobs.cancel.input')).toEqual([{job_id: 'job-1'}]);
		await run(() => daemon.emit({JobCancelled: {job_id: 'job-1'}}));
		await waitForText('Not delivered');
	});

	test('shows a drop started elsewhere, with the time left, and why it ended', async () => {
		const drop = {
			drop_id: 'd1',
			job_id: 'job-9',
			device_id: 'phone',
			device_name: 'Phone',
			state: 'waiting',
			cause: null as string | null,
			reason: null,
			file_count: 1,
			total_bytes: 100,
			sent_bytes: 0,
			expires_at: new Date(Date.now() + 90_500).toISOString() as string | null,
			started_at: new Date().toISOString()
		};
		const old = {...drop, drop_id: 'd0', job_id: 'job-0', state: 'failed', cause: 'unreachable', expires_at: null};
		const daemon = fakeDaemon({
			'query:devices.list': [phone],
			'query:network.wingdrop.peers': [],
			'query:network.wingdrop.incoming': [],
			'query:network.wingdrop.outgoing': () => [{...drop}, old],
			'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}}
		});
		await mount(<Wingdrop />, {daemon, platform: fakePlatform({})});
		await waitFor(
			() => /Waiting for Phone to accept… 1:(30|31) left/.test(document.body.textContent ?? ''),
			'the time left'
		);
		expect(allByRole('progressbar')).toEqual([]);

		Object.assign(drop, {state: 'sending', sent_bytes: 25, expires_at: null});
		await run(() => daemon.emit({WingdropSendUpdated: {drop}}));
		await waitForText('Sending… 25%');

		// It stands still until the phone is back, and can still be stopped.
		Object.assign(drop, {state: 'paused'});
		await run(() => daemon.emit({WingdropSendUpdated: {drop}}));
		await waitForText('Paused at 25%');
		expect(allByRole('progressbar', 'Sending to Phone')[0]?.getAttribute('aria-valuenow')).toBe('25');
		expect(button('Cancel sending to Phone')).toBeTruthy();

		Object.assign(drop, {state: 'cancelled', cause: 'receiver_cancelled'});
		await run(() => daemon.emit({WingdropSendUpdated: {drop}}));
		await waitForText('Phone stopped the transfer');
	});

	test('does not repeat how an earlier drop ended', async () => {
		const daemon = fakeDaemon({
			'query:devices.list': [phone],
			'query:network.wingdrop.peers': [],
			'query:network.wingdrop.incoming': [],
			'query:network.wingdrop.outgoing': [
				{drop_id: 'd0', job_id: 'job-0', device_id: 'phone', device_name: 'Phone', state: 'failed', cause: 'unreachable', file_count: 1, total_bytes: 1, sent_bytes: 0}
			],
			'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}}
		});
		await mount(<Wingdrop />, {daemon, platform: fakePlatform({})});
		await waitForText('Online');
		expect(document.body.textContent).not.toContain('Could not reach');
	});

	test('offers to pair again instead of sending to a device without the pairing', async () => {
		const daemon = fakeDaemon({
			'query:devices.list': [phone],
			'query:network.wingdrop.peers': [],
			'query:network.wingdrop.incoming': [],
			'query:network.wingdrop.outgoing': [],
			'query:network.devices.list': {devices: [{id: 'phone', name: 'Phone', isConnected: false, health: {severity: 'error', reasons: ['not_paired_there', 'unreachable']}}], unpairedCallers: []},
			'query:config.app.get': {wingdrop: {enabled: true, review_senders: false}}
		});
		await mount(<><Wingdrop /><Dialogs /></>, {
			daemon,
			platform: fakePlatform({openFilePickerDialog: async () => ['/home/user/photo.jpg']})
		});
		await waitForText('Phone has no record of this pairing. Pair the devices again.');
		await click(allByRole('button', /Phone/)[0]!);
		await waitForText('Pair Phone again');
		expect(daemon.callsTo(SEND)).toEqual([]);
	});

	test('sends the files dropped on the window to the device chosen next', async () => {
		let drop!: (event: {type: 'drop'; paths: string[]}) => void;
		const daemon = fakeDaemon({...idle, [SEND]: {id: 'job-1', job_name: 'wingdrop_send'}});
		await mount(<Wingdrop />, {
			daemon,
			platform: fakePlatform({
				onExternalFileDrop: async (callback) => {
					drop = callback;
					return () => {};
				}
			})
		});
		await waitForText('Online');
		await run(() => drop({type: 'drop', paths: ['/home/user/a.pdf', '/home/user/Photos']}));
		await waitForText('2 items ready. Choose the device that gets them.');
		await click(allByRole('button', /Online/)[0]!);
		await waitFor(() => daemon.callsTo(SEND).length, 'the offer');
		expect(daemon.callsTo(SEND)).toEqual([
			{device_id: 'phone', paths: ['/home/user/a.pdf', '/home/user/Photos'].map(local)}
		]);
		expect(document.body.textContent).not.toContain('items ready');
	});

	test('in a browser, picks files of the server and says so', async () => {
		const server = deviceFixture({id: 'server', name: 'Server', slug: 'server', is_current: true});
		const entry = (path: string, kind: string, name: string, extension: string | null = null) => ({
			...fileFixture({id: path, name, extension}),
			kind,
			wing_path: {Physical: {device_slug: 'server', path}}
		});
		const listings: Record<string, unknown[]> = {
			'/srv/files': [entry('/srv/files/Work', 'Directory', 'Work')],
			'/srv/files/Work': [entry('/srv/files/Work/plan.pdf', 'File', 'plan', 'pdf')]
		};
		const daemon = fakeDaemon({
			...idle,
			'query:devices.list': [phone, server],
			'query:locations.list': {
				locations: [{id: 'l1', name: 'Files', wing_path: {Physical: {device_slug: 'server', path: '/srv/files'}}}]
			},
			'query:files.directory_listing': (input: unknown) => ({
				files: listings[(input as {path: {Physical: {path: string}}}).path.Physical.path] ?? []
			}),
			[SEND]: {id: 'job-1', job_name: 'wingdrop_send'}
		});
		await mount(<><Wingdrop /><Dialogs /></>, {
			daemon,
			platform: fakePlatform({platform: 'web', openFilePickerDialog: undefined, showWindow: undefined})
		});
		await waitForText('In the browser you send files that are on the server');
		await click(await waitFor(() => allByRole('button', /Online/)[0], 'the phone'));
		await waitForText('These files are on Server, the device that runs WingDrive.');
		await click(await waitFor(() => allByRole('button', 'Files')[0], 'the location'));
		await click(await waitFor(() => allByRole('button', 'Work')[0], 'the folder'));
		await waitForText('plan.pdf');
		await click(byText('plan.pdf'));
		await click(button('Send 1 file'));
		await waitFor(() => daemon.callsTo(SEND).length, 'the offer');
		expect(daemon.callsTo(SEND)).toEqual([{device_id: 'phone', paths: [local('/srv/files/Work/plan.pdf')]}]);
	});

	test('waits in Portuguese', async () => {
		await offerFile('pt');
		await waitForText('Aguardando Phone aceitar…');
	});
});
