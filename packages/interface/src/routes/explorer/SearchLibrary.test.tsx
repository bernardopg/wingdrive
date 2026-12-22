import {GlobalRegistrator} from '@happy-dom/global-registrator';
import type {SearchWorkspace} from '@wingdrive/ts-client';
import {afterEach, beforeEach, expect, it, mock} from 'bun:test';
import {act, type ReactNode} from 'react';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
Object.assign(globalThis, {IS_REACT_ACT_ENVIRONMENT: true});
const {createRoot} = await import('react-dom/client');
let workspace: SearchWorkspace;
let library: string;
let rejectWrite: boolean;
const writes: SearchWorkspace[] = [];
const restore = mock((_: string) => {});
const close = mock(() => {});
const refresh = mock(() => {});
const update = mock(() => {});
const preview = mock(() => {});

mock.module('../../i18n', () => ({
	useTranslation: () => ({t: (key: string) => key})
}));
mock.module('./ExplorerDialog', () => ({
	ExplorerDialog: ({children}: {children: ReactNode}) => children
}));
mock.module('./context', () => ({
	useExplorer: () => ({
		mode: {type: 'search', query: 'winter', scope: 'library'},
		searchFilters: {},
		sortBy: 'name',
		sortDirection: 'Asc',
		viewSettings: {showHiddenFiles: true},
		setSearchFilters: mock(() => {}),
		enterSearchMode: mock(() => {}),
		openQuickPreview: preview
	})
}));
mock.module('./SelectionContext', () => ({
	useSelection: () => ({selectedFiles: [{id: 'a'}, {id: 'b'}]})
}));
mock.module('../../components/TabManager', () => ({
	useTabManager: () => ({activeTabId: 'tab', updateExplorerState: update})
}));
mock.module('../../contexts/WingDriveContext', () => ({
	useWingDriveClient: () => ({
		getCurrentLibraryId: () => library,
		execute: async () => ({locations: []})
	}),
	useLibraryQuery: ({type}: {type: string}) => {
		if (type === 'locations.list') return {data: {locations: []}};
		if (type === 'files.by_id')
			return {data: {kind: 'File', name: 'Photo', wing_path: {}}};
		return {data: workspace, refetch: refresh};
	},
	useLibraryMutation: () => ({
		mutate(
			value: SearchWorkspace,
			callbacks: {onSuccess(): void; onError(): void}
		) {
			writes.push(value);
			if (rejectWrite) callbacks.onError();
			else callbacks.onSuccess();
		}
	})
}));
const {SearchLibrary} = await import('./SearchLibrary');
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const show = () =>
	act(async () =>
		root.render(<SearchLibrary onRestore={restore} onClose={close} />)
	);
const click = (text: string) =>
	act(async () => {
		const element = Array.from(host.querySelectorAll('button')).find(
			(b) => b.textContent === text
		);
		if (!element) throw new Error(text);
		element.click();
	});
const change = (element: HTMLInputElement | HTMLSelectElement, value: string) =>
	act(async () => {
		const set = Object.getOwnPropertyDescriptor(
			Object.getPrototypeOf(element),
			'value'
		)!.set!;
		set.call(element, value);
		element.dispatchEvent(
			new Event(element.tagName === 'SELECT' ? 'change' : 'input', {
				bubbles: true
			})
		);
	});
const fill = (key: string, value: string) =>
	change(
		host.querySelector<HTMLInputElement>(
			`[aria-label="search.libraryTools.${key}"]`
		)!,
		value
	);
beforeEach(async () => {
	library = 'library';
	rejectWrite = false;
	writes.length = 0;
	for (const spy of [close, restore, refresh, update, preview])
		spy.mockClear();
	workspace = {
		library_id: library,
		version: 1,
		revision: 7,
		recent: ['summer'],
		history_limit: 5,
		saved: [
			{
				name: 'Saved',
				text: 'autumn',
				folder: false,
				sort_by: 'size',
				direction: 'Desc',
				filters: {},
				semantic: false,
				by_topic: false
			}
		],
		collections: [{name: 'Photos', members: ['a']}]
	};
	host = document.createElement('div');
	document.body.append(host);
	root = createRoot(host);
	await show();
});
afterEach(async () => {
	await act(async () => root.unmount());
	host.remove();
});

it('restores sort and query only while the same library is open', async () => {
	await click('Savedautumn');
	expect(update).toHaveBeenCalledWith('tab', {
		sortBy: 'size',
		sortDirection: 'Desc'
	});
	expect(restore).toHaveBeenCalledWith('autumn');
	expect(close).toHaveBeenCalledTimes(1);
	library = 'other';
	await click('Savedautumn');
	await click('search.libraryTools.deleteSearch');
	expect(writes).toHaveLength(0);
	expect(close).toHaveBeenCalledTimes(1);
	await show();
	expect(host.querySelector('[role=alert]')?.textContent).toContain(
		'unavailable'
	);
});

it('retains revision and filters on save and offers a reload on conflict', async () => {
	await fill('searchName', '  Cold  ');
	await click('search.libraryTools.save');
	expect(writes[0]).toMatchObject({revision: 7, library_id: library});
	expect(writes[0].saved[1]).toMatchObject({
		name: 'Cold',
		text: 'winter',
		root: null,
		filters: {include_hidden: true}
	});
	expect(refresh).toHaveBeenCalledTimes(1);
	rejectWrite = true;
	await click('search.libraryTools.deleteSearch');
	expect(writes[1].saved).toEqual([]);
	expect(host.querySelector('[role=alert]')?.textContent).toContain(
		'writeError'
	);
	await click('search.libraryTools.reload');
	expect(refresh).toHaveBeenCalledTimes(2);
});

it('deduplicates members, creates a named selection and deletes the collection', async () => {
	await click('search.libraryTools.add');
	expect(writes[0].collections[0].members).toEqual(['a', 'b']);
	await fill('collectionName', ' New ');
	await click('search.libraryTools.create');
	expect(writes[1].collections[1]).toEqual({
		name: 'New',
		members: ['a', 'b']
	});
	await click('search.libraryTools.deleteCollection');
	expect(writes[2].collections).toEqual([]);
});

it('clears history when disabled and reopens a recent search', async () => {
	const [limit, recent] = Array.from(host.querySelectorAll('select'));
	await change(limit, '0');
	expect(writes[0]).toMatchObject({history_limit: 0, recent: []});
	await click('search.libraryTools.clear');
	expect(writes[1].recent).toEqual([]);
	await change(recent, 'summer');
	expect(restore).toHaveBeenCalledWith('summer');
	expect(close).toHaveBeenCalledTimes(1);
});

it('previews and removes one collection member without editing the saved searches', async () => {
	const details = host.querySelector('details')!;
	await act(async () => {
		details.open = true;
		details.dispatchEvent(new Event('toggle'));
	});
	await click('Photo');
	expect(preview).toHaveBeenCalledWith('a');
	await click('search.libraryTools.remove');
	expect(writes[0].collections[0].members).toEqual([]);
	expect(writes[0].saved).toEqual(workspace.saved);
});

it('refuses to restore an unavailable folder and allows a saved search rename', async () => {
	workspace.saved[0].folder = true;
	await click('Savedautumn');
	expect(host.querySelector('[role=alert]')?.textContent).toContain('repair');
	expect(close).not.toHaveBeenCalled();
	await click('search.libraryTools.rename');
	await fill('name', ' Edited ');
	await click('search.libraryTools.rename');
	expect(writes[0].saved[0]).toMatchObject({name: 'Edited', text: 'autumn'});
});
