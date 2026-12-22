import {beforeAll, describe, expect, test} from 'bun:test';

import {i18n} from '../../i18n';
import {cancelReason, describeWingdropError} from './wingdropErrors';

beforeAll(() => i18n.changeLanguage('en'));

describe('describeWingdropError', () => {
	test.each([
		['Error in job execution: Phone declined the files', 'Phone declined the files'],
		['Job execution failed: Phone did not answer in time', 'Phone did not answer in time. Send again when someone is at that device.'],
		['Phone cancelled the drop', 'Phone stopped the transfer'],
		['Job execution failed: Sending /home/user/a.pdf failed: Connection failed: reset', 'Could not send a.pdf to Phone: reset'],
		['Phone refused the offer: disk full', 'Phone refused the files: disk full'],
		['Error in job execution: Could not reach Phone. Check that it is on and WingDrive is open there (timeout)', 'Could not reach Phone. Check that it is on and WingDrive is open there.'],
		['Could not reach Phone. Check that it is on and WingDrive is open there (networking is not running)', 'Networking is off on this device. Turn it on in Settings, Services.'],
		['The files were sent, but Phone did not confirm the drop: timeout', 'The files were sent, but Phone did not confirm it. Check there before sending again.'],
		['Phone did not keep the files: disk full', 'Phone did not keep the files: disk full'],
		['Something new', 'Something new'],
		['', 'The transfer failed without giving a reason']
	])('%s', (error, shown) => {
		expect(describeWingdropError(error, 'Phone')).toBe(shown);
	});

	test('speaks Portuguese', async () => {
		await i18n.changeLanguage('pt');
		expect(describeWingdropError('Celular declined the files', 'Celular')).toBe('Celular recusou os arquivos');
		await i18n.changeLanguage('en');
	});
});

test('cancelReason leaves out a text that only says the drop was cancelled', () => {
	expect(cancelReason('Cancelled by the sending device')).toBeNull();
	expect(cancelReason(undefined)).toBeNull();
	expect(cancelReason('The sending device stopped responding')).toBe('the other device stopped responding');
	expect(cancelReason('No data for 30 minutes')).toBe('No data for 30 minutes');
});
