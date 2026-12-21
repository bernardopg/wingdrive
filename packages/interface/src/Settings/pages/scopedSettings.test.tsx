import {afterEach, expect, test} from 'bun:test';
import {
	act,
	cleanup,
	click,
	fakeDaemon,
	fakePlatform,
	mount,
	waitFor,
	waitForText
} from '../../__tests__/harness';

const {LibrarySettings} = await import('./LibrarySettings');
const {PrivacySettings} = await import('./PrivacySettings');
afterEach(cleanup);
test('switching libraries does not reuse a pending or failed setting', async () => {
	const daemon = fakeDaemon({
		'query:libraries.list': [],
		'query:config.library.get': () => ({
			auto_track_system_volumes:
				daemon.client.getCurrentLibraryId() === 'library-1'
		}),
		'action:config.library.update.input': () => {
			throw new Error('disk full');
		}
	});
	const view = await mount(<LibrarySettings />, {daemon});
	const toggle = () =>
		view.host.querySelector<HTMLButtonElement>('[role=switch]');
	await waitFor(
		() => toggle()?.getAttribute('aria-checked') === 'true',
		'first library'
	);
	await click(toggle()!);
	await waitFor(() => !toggle()?.disabled, 'write rejected');
	expect(daemon.callsTo('action:config.library.update.input')).toEqual([
		{auto_track_system_volumes: false}
	]);
	expect(toggle()?.getAttribute('aria-checked')).toBe('true');
	await act(() => daemon.client.switchToLibrary('second'));
	await waitFor(
		() => toggle()?.getAttribute('aria-checked') === 'false',
		'other library'
	);
	expect(daemon.callsTo('action:config.library.update.input')).toHaveLength(
		1
	);
});
test('clearing history preserves saved searches and revision', async () => {
	const state = {
		library_id: 'library-1',
		recent: ['private'],
		history_limit: 20,
		saved: [{name: 'work'}],
		collections: [],
		revision: 3,
		version: 1
	};
	const daemon = fakeDaemon({
		'query:search.workspace': state,
		'action:search.save_workspace.input': {revision: 4}
	});
	const view = await mount(<PrivacySettings />, {daemon});
	await waitForText('Remember searches');
	await click(view.host.querySelector<HTMLButtonElement>('[role=switch]')!);
	expect(daemon.callsTo('action:search.save_workspace.input')).toEqual([
		{...state, recent: [], history_limit: 0}
	]);
});

test('library removal requires an exact inactive name and excludes the current library', async () => {
	const daemon = fakeDaemon({
		'query:libraries.list': [
			{id: 'library-1', name: 'Current', path: '/Current'},
			{id: 'other', name: 'Archive', path: '/Archive'}
		],
		'query:config.library.get': {auto_track_system_volumes: true},
		'action:libraries.delete.input': {library_id: 'other', name: 'Archive'}
	});
	const {host} = await mount(<LibrarySettings />, {daemon});
	await waitForText('Delete another library');
	expect(host.querySelector('option[value="library-1"]')).toBeNull();
	const select = host.querySelector('select')!;
	await act(async () => {
		select.value = 'other';
		select.dispatchEvent(new Event('change', {bubbles: true}));
	});
	const {type} = await import('../../__tests__/harness');
	const input = host.querySelector('input')!;
	const submit = host.querySelector<HTMLButtonElement>('form button')!;
	await type(input, 'archive');
	expect(submit.disabled).toBe(true);
	await type(input, 'Archive');
	expect(submit.disabled).toBe(false);
	await click(submit);
	expect(daemon.callsTo('action:libraries.delete.input')).toEqual([
		{library_id: 'other', delete_data: true}
	]);
});

const {useAppearanceSync} = await import('../../hooks/useAppearanceSync');
function Owner() {
	useAppearanceSync();
	return null;
}

test('main applies only portable fields with Settings closed', async () => {
	const daemon = fakeDaemon({
		'query:config.app.get': {preferences: {theme: 'dark', language: 'en'}},
		'action:config.app.update.input': {success: true}
	});
	const platform = fakePlatform({
		getCurrentWindowLabel: () => 'main',
		appearanceSync: async (action) => ({
			status: 'pending',
			profile: action === 'tick' ? {theme: 'light', language: 'pt', terminal_command: 'unsafe'} : null
		})
	});
	await mount(<Owner />, {platform, daemon});
	const writes = () => daemon.callsTo('action:config.app.update.input');
	await waitFor(() => writes().length === 1, 'remote change');
	expect(writes()).toEqual([{theme: 'light', language: 'pt'}]);
});

test('a local edit during remote I/O prevents applying a stale profile', async () => {
	let edited = false;
	const daemon = fakeDaemon({
		'query:config.app.get': () => ({preferences: {theme: edited ? 'slate' : 'dark', language: 'en'}})
	});
	const platform = fakePlatform({
		getCurrentWindowLabel: () => 'main',
		appearanceSync: async (action) => {
			if (action === 'tick') edited = true;
			return {status: 'pending', profile: {theme: 'light', language: 'pt'}};
		}
	});
	await mount(<Owner />, {platform, daemon});
	await waitFor(() => daemon.callsTo('query:config.app.get').length >= 2, 'recheck');
	expect(daemon.callsTo('action:config.app.update.input')).toEqual([]);
});
