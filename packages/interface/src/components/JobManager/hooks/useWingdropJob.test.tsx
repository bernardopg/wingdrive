/** What the job list says about a drop this device sends. */
import {cleanup, fakeDaemon, mount, run, waitFor, waitForText, type Answer} from '../../../__tests__/harness';
import {afterEach, describe, expect, test} from 'bun:test';
import type {JobListItem} from '../types';

const {useWingdropJob} = await import('./useWingdropJob');

const OUTGOING = 'query:network.wingdrop.outgoing';
const INFO = 'query:jobs.info';

afterEach(cleanup);

const job = (overrides: Partial<JobListItem> = {}) =>
	({id: 'job-1', name: 'wingdrop_send', status: 'running', progress: 0, ...overrides}) as JobListItem;
const drop = (overrides: object = {}) => ({
	drop_id: 'd1',
	job_id: 'job-1',
	device_id: 'phone',
	device_name: 'Phone',
	state: 'waiting',
	cause: null,
	reason: null,
	file_count: 1,
	total_bytes: 100,
	sent_bytes: 0,
	expires_at: null,
	...overrides
});

function Row({job}: {job: JobListItem}) {
	return <p>{useWingdropJob(job) ?? 'nothing'}</p>;
}
async function show(item: JobListItem, answers: Record<string, Answer>) {
	const daemon = fakeDaemon(answers);
	await mount(<Row job={item} />, {daemon});
	return daemon;
}

describe('useWingdropJob', () => {
	test('names the device it waits for, with the time left', async () => {
		await show(job(), {[OUTGOING]: [drop({expires_at: new Date(Date.now() + 65_500).toISOString()})]});
		await waitFor(() => /^Waiting for Phone to accept… 1:0[56] left$/.test(document.body.textContent ?? ''), 'time left');
	});

	test('names the file that is sent', async () => {
		const path = {Physical: {device_slug: 'local', path: '/home/user/photo.jpg'}};
		await show(job({generic_progress: {current_path: path} as JobListItem['generic_progress']}), {
			[OUTGOING]: [drop({state: 'sending'})]
		});
		await waitForText('Sending photo.jpg to Phone');
	});

	test('says that a paused drop waits for the device', async () => {
		await show(job(), {[OUTGOING]: [drop({state: 'paused', sent_bytes: 40})]});
		await waitForText('Waiting for Phone to come back');
	});

	test('says why it failed from the cause, without the text of the job', async () => {
		const daemon = await show(job({status: 'failed'}), {
			[OUTGOING]: [drop({state: 'failed', cause: 'turned_off', reason: 'x'})]
		});
		await waitForText('Phone is not receiving files. Turn on "Receive files" in its settings.');
		expect(daemon.callsTo(INFO)).toEqual([]);
	});

	test('reads the error of a job from before the daemon started', async () => {
		await show(job({status: 'failed'}), {
			[OUTGOING]: [],
			[INFO]: {error_message: 'Job execution failed: Phone refused the offer: disk full'}
		});
		await waitForText('Phone refused the offer: disk full');
	});

	test('leaves other jobs alone', async () => {
		const daemon = await show(job({name: 'file_copy'}), {});
		await run(() => {});
		expect(document.body.textContent).toBe('nothing');
		expect(daemon.calls).toEqual([]);
	});
});
