import {afterEach, expect, test} from 'bun:test';
import {button, cleanup, click, fakeDaemon, mount, type, waitForText, type Answer} from '../../__tests__/harness';

const {PairingModal} = await import('./PairingModal');

afterEach(cleanup);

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
