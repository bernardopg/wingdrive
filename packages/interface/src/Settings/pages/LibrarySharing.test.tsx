import {afterEach, describe, expect, mock, test} from 'bun:test';
import {button, cleanup, click, fakeDaemon, fakePlatform, mount, waitFor, waitForText, type Answer} from '../../__tests__/harness';
import {DEVICES, LIBRARY, managedLibrary} from '../../__tests__/accessFixtures';
import type {Platform} from '../../contexts/PlatformContext';

const {Toaster} = await import('@wingdrive/primitives');
const {LibrarySharing} = await import('./LibrarySharing');

afterEach(cleanup);

const protection = {
	library_id: 'library-1',
	name: 'Taxes',
	path: '/libs/Taxes.winglibrary',
	encrypted_at_rest: true,
	unlocked: true,
	sharing_policy: 'off',
	sharing_chosen: false
};

const radio = (value: string) => document.body.querySelector<HTMLInputElement>(`input[type=radio][value=${value}]`)!;

async function open(state: Partial<typeof protection> = {}, answers: Record<string, Answer> = {}, platform: Partial<Platform> = {}, language = 'en') {
	let current = {...protection, ...state};
	const daemon = fakeDaemon({
		'query:libraries.protection': () => [current],
		'action:libraries.set_sharing.input': (input: unknown) => {
			current = {...current, sharing_policy: (input as {policy: string}).policy, sharing_chosen: true};
			return current;
		},
		...answers
	});
	await mount(
		<>
			<LibrarySharing libraryId="library-1" />
			<Toaster />
		</>,
		{daemon, platform: fakePlatform(platform), language}
	);
	return daemon;
}

describe('library sharing', () => {
	test('a protected library says that nothing is shared until a policy is chosen', async () => {
		const daemon = await open();
		await waitForText('shares nothing until you choose a policy');
		expect(radio('off').checked).toBe(true);

		await click(radio('paired_devices'));
		await waitFor(() => radio('paired_devices').checked, 'the new policy');
		expect(daemon.callsTo('action:libraries.set_sharing.input')).toEqual([{policy: 'paired_devices'}]);
		expect(document.body.textContent).not.toContain('shares nothing until you choose a policy');
	});

	test('the default can be chosen too, which ends the notice', async () => {
		const daemon = await open();
		await waitForText('shares nothing until you choose a policy');
		await click(radio('off'));
		await waitFor(() => !document.body.textContent?.includes('shares nothing until you choose'), 'the notice to go');
		expect(daemon.callsTo('action:libraries.set_sharing.input')).toEqual([{policy: 'off'}]);
	});

	test('a refused change keeps the policy and shows why', async () => {
		await open({sharing_chosen: true}, {
			'action:libraries.set_sharing.input': () => {
				throw new Error('disk full');
			}
		});
		await waitFor(() => radio('off'), 'the policies');
		await click(radio('unrestricted'));
		await waitForText('disk full');
		expect(radio('off').checked).toBe(true);
	});

	test('locking moves every window to another open library', async () => {
		const setCurrentLibraryId = mock(async (_id: string) => {});
		const daemon = await open(
			{},
			{
				'action:libraries.lock.input': {...protection, unlocked: false},
				'query:libraries.list': [{id: 'library-1'}, {id: 'library-2'}]
			},
			{setCurrentLibraryId} as Partial<Platform>
		);
		await waitForText('Lock now');
		await click(button('Lock now'));
		await waitForText('Taxes is locked.');
		expect(daemon.callsTo('action:libraries.lock.input')).toEqual([{library_id: 'library-1'}]);
		expect(setCurrentLibraryId.mock.calls).toEqual([['library-2']]);
	});

	test('locking the only library leaves none selected, and a failure is shown', async () => {
		let fail = true;
		const daemon = await open({}, {
			'query:libraries.protection': () => [{...protection, unlocked: fail}],
			'action:libraries.lock.input': () => {
				if (fail) throw new Error('still busy');
				return {...protection, unlocked: false};
			},
			'query:libraries.list': []
		});
		await waitForText('Lock now');
		await click(button('Lock now'));
		await waitForText('Could not lock the library: still busy');
		expect(daemon.client.getCurrentLibraryId()).toBe('library-1');
		fail = false;
		await click(button('Lock now'));
		await waitFor(() => daemon.client.getCurrentLibraryId() === null, 'no library');
		await waitForText('Open the library with its password to use it again.');
		expect(document.body.textContent).not.toContain('Lock now');
		expect(radio('off').disabled).toBe(true);
	});

	test('a library without a password has a policy but no lock', async () => {
		await open({encrypted_at_rest: false, sharing_policy: 'unrestricted'});
		await waitForText('This library has no password.');
		expect(radio('unrestricted').checked).toBe(true);
		expect(document.body.textContent).not.toContain('Lock now');
		expect(document.body.textContent).not.toContain('shares nothing until you choose');
	});

	test('a browser is told that it cannot unlock the library again', async () => {
		await open({}, {}, {platform: 'web'});
		await waitForText('The browser cannot unlock it');
	});

	test('says below the policy who may use the library, but not while it is locked', async () => {
		await open({sharing_chosen: true}, {[LIBRARY]: managedLibrary(), [DEVICES]: []});
		await waitForText('Who may use this library');
		// "off" is the policy here, and it stops everything that the section gives.
		await waitForText('Sharing is off, so no other device can use this library now.');
		cleanup();
		await open({unlocked: false}, {[LIBRARY]: managedLibrary(), [DEVICES]: []});
		await waitForText('Unlocked in this session');
		expect(document.body.textContent).not.toContain('Who may use this library');
	});

	test('the section is translated', async () => {
		await open({}, {}, {}, 'pt');
		await waitForText('não compartilha nada até você escolher uma política');
		expect(document.body.textContent).toContain('Criptografada no disco');
		expect(document.body.textContent).toContain('Desbloqueada nesta sessão');
	});
});
