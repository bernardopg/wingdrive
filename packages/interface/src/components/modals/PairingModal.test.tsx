import {afterEach, describe, expect, test} from 'bun:test';
import {allByRole, button, cleanup, click, fakeDaemon, mount, settle, type, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {deviceAccess, DEVICES, pairedDevice, pairedDevices, SET_DEVICE, unknownMethod} from '../../__tests__/accessFixtures';

const {PairingModal} = await import('./PairingModal');
const {seenQuestions} = await import('../Access/questionQueue');

afterEach(() => {
	cleanup();
	seenQuestions.reset();
});

const words = 'abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abuot';
const failWith = (message: string): Answer => () => {
	throw new Error(message);
};

/** The dialog against a daemon with these sessions, which answers a pairing the given way. */
async function open(mode: 'generate' | 'join', pairing: Answer, sessions: unknown[] = []) {
	const daemon = fakeDaemon({
		'query:network.pair.status': {sessions},
		'action:network.pair.generate.input': pairing,
		'action:network.pair.join.input': pairing,
		'action:network.pair.cancel.input': {cancelled: true}
	});
	await mount(<PairingModal isOpen onClose={() => {}} mode={mode} />, {daemon});
	return daemon;
}

const codeField = () => document.body.querySelector('textarea') as HTMLTextAreaElement;

async function join(message: string) {
	const daemon = await open('join', failWith(message));
	await type(codeField(), words);
	await click(button('Join'));
	await waitForText('Failed to join');
	return daemon;
}

test('a misspelled word is named, and the words stay in the field', async () => {
	const daemon = await join('Operation failed: Invalid input: Word 12 is not a word of a code: abuot');
	await waitForText('Word 12, “abuot”, is not a word of a code. Check the spelling.');
	expect(daemon.callsTo('action:network.pair.join.input')).toEqual([{code: words, node_id: null}]);
	expect(codeField().value).toBe(words);
	expect(codeField().disabled).toBe(false);
});

test('a code of the wrong length says how many words it has', async () => {
	await join('Invalid input: A code has 12 words, and this one has 11');
	await waitForText('A code has 12 words, and this one has 11.');
});

test('a code that no device shows says what to check', async () => {
	await join('Connection failed: No device shows this code now');
	await waitForText('No device shows this code now. Check the words and that both devices are online');
});

test('an unknown reason stays, without the names of the layers', async () => {
	await open('generate', failWith('Operation failed: Internal error: networking is off'));
	await click(button('Generate Pairing Code'));
	await waitForText('Failed to generate code');
	expect(document.body.textContent).toContain('networking is off');
	expect(document.body.textContent).not.toContain('Internal error');
});

test('a browser does not correct the words', async () => {
	await open('join', failWith('unused'));
	expect(codeField().getAttribute('spellcheck')).toBe('false');
	expect(codeField().getAttribute('autocorrect')).toBe('off');
	expect(codeField().getAttribute('autocapitalize')).toBe('none');
});

test('a failed session leaves the form usable, a running one locks it', async () => {
	await open('join', failWith('unused'), [{id: 'session-1', state: {Failed: {reason: 'timeout'}}}]);
	expect(codeField().disabled).toBe(false);
	cleanup();
	await open('join', failWith('unused'), [{id: 'session-1', state: 'Connecting'}]);
	await waitForText('Cancel');
	expect(codeField().disabled).toBe(true);
});

describe('the question at the end of a pairing', () => {
	const PHONE = '0f8fad5b-d9cb-469f-a165-70867728950e';
	const phone = deviceAccess({device_id: PHONE});
	const radios = () => [...document.body.querySelectorAll<HTMLInputElement>('input[type=radio]')];

	async function pair(mode: 'generate' | 'join', answers: Record<string, Answer> = {}) {
		let closed = 0;
		const daemon = fakeDaemon({
			// A pairing of another day is still in the list. It is not the one of this dialog.
			'query:network.pair.status': {sessions: [{id: 'old', state: 'Completed', remote_device_id: 'old-device'}]},
			'action:network.pair.generate.input': {code: words, session_id: 'session-1', qr_json: '{}', expires_at: '2026-12-29T10:05:00Z', node_id: null},
			'action:network.pair.join.input': {paired_device_id: PHONE, device_name: 'Phone'},
			'action:network.pair.cancel.input': {cancelled: true},
			'query:network.devices.list': pairedDevices(pairedDevice({id: PHONE})),
			[DEVICES]: [phone],
			...answers
		});
		await mount(<PairingModal isOpen onClose={() => closed++} mode={mode} />, {daemon});
		if (mode === 'join') {
			await type(codeField(), words);
			await click(button('Join'));
		} else {
			await click(button('Generate Pairing Code'));
			await waitForText(words);
			daemon.answer('query:network.pair.status', {
				sessions: [
					{id: 'old', state: 'Completed', remote_device_id: 'old-device'},
					{id: 'session-1', state: 'Completed', remote_device_id: PHONE}
				]
			});
		}
		return {daemon, closed: () => closed};
	}

	test('comes on the device that types the code', async () => {
		const {daemon, closed} = await pair('join', {[SET_DEVICE]: {access: {...phone, choice: 'nothing'}, unchanged: []}});
		await waitForText('What may this device see?');
		await waitForText('Phone is paired with this computer now.');
		expect(radios().map((radio) => radio.checked)).toEqual([false, false, false]);
		expect((button('Save') as HTMLButtonElement).disabled).toBe(true);
		await click(radios()[2]!);
		await click(button('Save'));
		await waitForText('Saved. Phone sees none of your libraries.');
		expect(daemon.callsTo(SET_DEVICE)).toEqual([{device_id: PHONE, choice: {type: 'nothing'}}]);
		await click(button('Done'));
		expect(closed()).toBe(1);
	});

	test('comes on the device that shows the code, and not for an older session', async () => {
		const {daemon, closed} = await pair('generate');
		expect(document.body.textContent).not.toContain('What may this device see?');
		// The dialog reads the session every second.
		await waitFor(() => document.body.textContent?.includes('Phone is paired with this computer now.'), 'the question', 4000);
		await click(button('Not now'));
		expect(closed()).toBe(1);
		// Closing gives nothing, and the notice about older devices leaves this one out.
		expect(daemon.callsTo(SET_DEVICE)).toEqual([]);
		expect(seenQuestions.has(`device:${PHONE}`)).toBe(true);
	});

	test('gives the focus back to the button that opened it', async () => {
		const opener = document.createElement('button');
		document.body.append(opener);
		opener.focus();
		const daemon = fakeDaemon({'query:network.pair.status': {sessions: []}});
		const view = await mount(<PairingModal isOpen onClose={() => {}} />, {daemon});
		await waitFor(() => document.activeElement?.closest('[role=dialog]'), 'the focus in the dialog');
		await view.rerender(<PairingModal isOpen={false} onClose={() => {}} />);
		await waitFor(() => document.activeElement === opener, 'the focus on the button');
	});

	test('waits for a device that the core does not list yet', async () => {
		const {daemon} = await pair('join', {[DEVICES]: []});
		await waitForText('What may this device see?');
		await waitForText('Loading…');
		expect(document.body.textContent).not.toContain('not paired with this computer');
		daemon.answer(DEVICES, [phone]);
		await waitFor(() => radios().length === 3, 'the answers', 4000);
	});

	test('stays open while the session ends', async () => {
		const {daemon, closed} = await pair('join');
		await waitFor(() => radios().length === 3, 'the answers');
		daemon.answer('query:network.pair.status', {sessions: []});
		await settle(5);
		expect(radios()).toHaveLength(3);
		expect(closed()).toBe(0);
	});

	test('an older core says that it needs an update, and the pairing still worked', async () => {
		await pair('join', {[DEVICES]: unknownMethod('query:access.devices')});
		await waitForText('This window is connected to an older WingDrive.');
		expect(document.body.textContent).toContain('Pairing successful!');
		expect(allByRole('button', 'Save')).toHaveLength(0);
	});
});
