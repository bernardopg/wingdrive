/** Sending to a paired device: what the row says from the offer to its end. */
import {
	allByRole,
	button,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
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

describe('sending with Wingdrop', () => {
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

	test('waits in Portuguese', async () => {
		await offerFile('pt');
		await waitForText('Aguardando Phone aceitar…');
	});
});
