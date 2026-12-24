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

	test('waits in Portuguese', async () => {
		await offerFile('pt');
		await waitForText('Aguardando Phone aceitar…');
	});
});
