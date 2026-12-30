import {afterEach, describe, expect, test} from 'bun:test';
import {button, cleanup, click, fakeDaemon, mount, openDialog, run, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {
	accessRequest,
	ANSWER,
	DEVICES,
	LIBRARY,
	libraryAccess,
	managerQuestion,
	REQUESTS
} from '../../__tests__/accessFixtures';
import type {AccessRequest} from '@wingdrive/ts-client';

const {Dialogs, Toaster} = await import('@wingdrive/primitives');
const {openAccessRequest} = await import('./AccessRequestDialog');

afterEach(cleanup);

const page = () => document.body.textContent ?? '';
const dialog = () => document.querySelector('[role=dialog]');
const copy = accessRequest({question: {type: 'library', library_id: 'music', library_name: 'Music'}});

/** A core with one open question, which an answer closes. */
async function open(request: AccessRequest, answers: Record<string, Answer> = {}) {
	let requests = [request];
	let manager: string | null = null;
	const daemon = fakeDaemon({
		[REQUESTS]: () => requests,
		[DEVICES]: [],
		[LIBRARY]: () => libraryAccess({manager_name: manager, code: manager && '1234 5678 9012'}),
		[ANSWER]: (input: unknown) => {
			requests = [];
			if ((input as {accept: boolean}).accept) manager = 'Server';
			return request;
		},
		...answers
	});
	await mount(
		<>
			<Dialogs />
			<Toaster />
		</>,
		{daemon}
	);
	if (request.question.type === 'look') throw new Error('has another dialog');
	const {question} = request;
	await openDialog(() => openAccessRequest(request, question));
	return daemon;
}

describe('another computer wants to manage a library', () => {
	test('shows the number, asks to compare it, and shows the manager that the core names', async () => {
		const daemon = await open(accessRequest());
		await waitForText('Server wants to manage “Photos”');
		expect(document.querySelector('output')!.getAttribute('aria-label')).toBe('Number to compare: 1234 5678 9012');
		expect(page()).toContain('Compare the two.');
		expect(page()).not.toContain('Another computer manages this library until now.');
		await click(button('Same number, accept'));
		await waitForText('Server manages “Photos” now.');
		expect(page()).not.toContain('wants to manage');
		expect(daemon.callsTo(ANSWER)).toEqual([{request_id: 'request-1', accept: true}]);
		await click(button('Done'));
		await waitFor(() => !dialog(), 'the dialog to close');
		expect(page()).not.toContain('answered on another screen');
	});

	test('the next Enter of somebody who types answers nothing', async () => {
		const daemon = await open(accessRequest());
		await waitFor(dialog, 'the question');
		await waitFor(() => document.activeElement?.closest('[role=dialog]') && document.activeElement.tagName === 'DIV', 'the focus on the text');
		expect(document.activeElement!.textContent).toContain('Compare the two.');
		expect(daemon.callsTo(ANSWER)).toEqual([]);
	});

	test('says when it takes the place of another computer', async () => {
		await open(accessRequest({question: managerQuestion({replaces: true})}));
		await waitForText('If you accept, Server takes its place.');
	});

	test('a refusal changes nothing and says when the question can come back', async () => {
		const daemon = await open(accessRequest());
		await waitFor(dialog, 'the question');
		await click(button('Refuse'));
		await waitForText('You refused. Nothing changed. Server can ask again');
		expect(daemon.callsTo(ANSWER)).toEqual([{request_id: 'request-1', accept: false}]);
		await waitFor(() => !dialog(), 'the dialog to close');
	});

	test('closing answers nothing', async () => {
		const daemon = await open(accessRequest());
		await waitFor(dialog, 'the question');
		await click(button('Not now'));
		await waitFor(() => !dialog(), 'the dialog to close');
		expect(daemon.callsTo(ANSWER)).toEqual([]);
	});

	test('closes when it was answered on another screen', async () => {
		const daemon = await open(accessRequest());
		await waitFor(dialog, 'the question');
		daemon.answer(REQUESTS, []);
		await run(() => daemon.emit({AccessChanged: {library_id: null, device_id: 'server'}}));
		await waitForText('This question was answered on another screen');
		await waitFor(() => !dialog(), 'the dialog to close');
		expect(daemon.callsTo(ANSWER)).toEqual([]);
	});
});

describe('another device wants to put a copy of its library here', () => {
	test('says what it shows, and accepts it', async () => {
		const daemon = await open(copy);
		await waitForText('Server wants to put a copy of “Music” here');
		expect(page()).toContain('Server sees none of your other libraries through it.');
		expect(page()).toContain('Another device introduced Server to this computer. Accept only if you know it.');
		await click(button('Accept the copy'));
		await waitForText('“Music” is on this computer now.');
		expect(daemon.callsTo(ANSWER)).toEqual([{request_id: 'request-1', accept: true}]);
	});

	test('a copy that does not arrive leaves the question open', async () => {
		await open(copy, {
			[ANSWER]: () => {
				throw new Error("Permission denied for action 'join': Server does not give this device access to the library, or cannot be reached. Allow it there first");
			}
		});
		await waitFor(dialog, 'the question');
		await click(button('Accept the copy'));
		await waitForText('The copy did not arrive. Check that Server is on and connected');
		expect(button('Accept the copy')).toBeDefined();
		expect(page()).not.toContain('is on this computer now');
	});

	test('a refusal is confirmed', async () => {
		await open(copy);
		await waitFor(dialog, 'the question');
		await click(button('Refuse'));
		await waitForText('You refused the copy. Nothing changed here.');
	});
});
