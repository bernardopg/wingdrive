import {beforeAll, describe, expect, test} from 'bun:test';

import type {WingdropCause, WingdropOutgoing} from '@wingdrive/ts-client';

import {i18n} from '../../i18n';
import {cancelReason, describeSentDrop, describeWingdropError} from './wingdropErrors';

beforeAll(() => i18n.changeLanguage('en'));

test('an error without a cause is shown as the core wrote it', () => {
	expect(describeWingdropError('Error in job execution: Phone declined the files')).toBe('Phone declined the files');
	expect(describeWingdropError('Job execution failed: Connection failed: reset')).toBe('reset');
	expect(describeWingdropError('')).toBe('The transfer failed without giving a reason');
});

describe('cancelReason', () => {
	test.each([
		['sender_cancelled', 'Cancelled by the sending device', null],
		['receiver_cancelled', 'Cancelled by the receiving device', null],
		['unreachable', 'The connection was lost', 'the other device stopped responding'],
		['not_paired', 'The devices are no longer paired', 'the devices are no longer paired'],
		['source_changed', 'The files changed while the drop was paused', 'the files changed on the other device'],
		['transfer_failed', 'Sending a.pdf failed', 'the other device could not send a file'],
		['other', 'No data for 30 minutes', 'No data for 30 minutes'],
		[null, undefined, null]
	] as [WingdropCause | null, string | undefined, string | null][])('%s', (cause, reason, shown) => {
		expect(cancelReason(cause, reason)).toBe(shown);
	});
});

describe('describeSentDrop', () => {
	const drop = (fields: Partial<WingdropOutgoing>) =>
		describeSentDrop({device_name: 'Phone', cause: null, reason: null, ...fields} as WingdropOutgoing);

	test('has nothing to explain while a drop runs, when it arrived, or when it was cancelled here', () => {
		for (const state of ['offering', 'waiting', 'sending', 'paused', 'completed'] as const) expect(drop({state})).toBeNull();
		expect(drop({state: 'cancelled', cause: 'sender_cancelled'})).toBeNull();
	});

	test.each([
		[{state: 'declined'}, 'Phone declined the files'],
		[{state: 'expired', cause: 'no_answer'}, 'Phone did not answer in time. Send again when someone is at that device.'],
		[{state: 'cancelled', cause: 'receiver_cancelled'}, 'Phone stopped the transfer'],
		[{state: 'failed', cause: 'not_paired', reason: 'Unknown device'}, 'Phone is not paired with this device any more. Pair them again.'],
		[{state: 'failed', cause: 'refused', reason: 'disk full'}, 'Phone refused the files: disk full'],
		[{state: 'failed', cause: 'transfer_failed', reason: 'a.pdf: Protocol error: no space left'}, 'Could not send a.pdf to Phone: no space left'],
		[{state: 'failed', cause: 'transfer_failed', reason: 'Nothing to send'}, 'Nothing to send'],
		[{state: 'failed', cause: 'source_changed', reason: 'a.pdf changed while the drop was paused'}, 'The files changed while the drop was paused, so it stopped. Send them again.'],
		[{state: 'failed', cause: 'not_writable', reason: 'This device cannot write to the folder for received files'}, 'Phone cannot save files in its folder. Choose another one in its settings.'],
		[{state: 'failed', cause: 'no_space', reason: 'This device does not have enough free space'}, 'Phone does not have enough free space for these files.'],
		[{state: 'failed', cause: 'networking_off', reason: 'networking is not running'}, 'Networking is off on this device. Turn it on in Settings, Services.'],
		[{state: 'failed', cause: 'other', reason: null}, 'The transfer failed without giving a reason']
	] as [Partial<WingdropOutgoing>, string][])('%j', (fields, shown) => {
		expect(drop(fields)).toBe(shown);
	});

	test('speaks Portuguese', async () => {
		await i18n.changeLanguage('pt');
		expect(drop({device_name: 'Celular', state: 'declined'})).toBe('Celular recusou os arquivos');
		await i18n.changeLanguage('en');
	});
});
