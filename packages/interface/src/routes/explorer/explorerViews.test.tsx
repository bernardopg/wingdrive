import {afterEach, beforeEach, describe, expect, mock, test} from 'bun:test';
import type {File, WingPath} from '@wingdrive/ts-client';
import {
	button,
	captureMenus,
	cleanup,
	click,
	contextMenu,
	doubleClick,
	fakeDaemon,
	fakeLayout,
	fakePlatform,
	fileFixture,
	settle,
	waitFor,
	waitForText,
	type Answer
} from '../../__tests__/harness';
import {laptopPath, mountExplorer} from '../../__tests__/explorerHarness';
import {deviceFixture, locationFixture} from '../../__tests__/fixtures';
import type {Platform} from '../../contexts/PlatformContext';

const {ExplorerView} = await import('./ExplorerView');

let restoreLayout = () => {};
beforeEach(() => {
	restoreLayout = fakeLayout();
});
afterEach(() => {
	cleanup();
	restoreLayout();
});

const at = (path: string, overrides: Partial<File>) =>
	fileFixture({...overrides, wing_path: laptopPath(path)});

const photos = at('/home/user/Documents/Photos', {name: 'Photos', extension: null, kind: 'Directory', content_kind: 'unknown'});
const beach = at('/home/user/Documents/beach.jpg', {name: 'beach', extension: 'jpg', content_kind: 'image'});
const notes = at('/home/user/Documents/notes.txt', {name: 'notes', extension: 'txt', content_kind: 'text', size: 10});
const sunset = at('/home/user/Documents/Photos/sunset.png', {name: 'sunset', extension: 'png', content_kind: 'image'});

interface ListingInput {
	path: WingPath;
	include_hidden: boolean;
	sort_by: string;
	sort_direction: string;
	folders_first: boolean;
}

/** A daemon with two folders: Documents (a folder and two files) and Documents/Photos. */
function library(extra: Record<string, Answer> = {}) {
	const tree: Record<string, File[]> = {
		'/home/user/Documents': [photos, beach, notes],
		'/home/user/Documents/Photos': [sunset]
	};
	return fakeDaemon({
		'query:jobs.list': {jobs: []},
		'query:devices.list': [deviceFixture()],
		'query:locations.list': {locations: [locationFixture()]},
		'query:volumes.list': {volumes: []},
		'query:wings.list': {wings: []},
		'query:files.templates': {templates: []},
		'query:files.vcs_status': {entries: []},
		'query:files.directory_listing': (input: unknown) => {
			const {path} = input as ListingInput;
			const files = ('Physical' in path ? tree[path.Physical.path] : undefined) ?? [];
			return {files, total_count: files.length, has_more: false};
		},
		...extra
	});
}

async function explore(options: {daemon?: ReturnType<typeof library>; platform?: Partial<Platform>; mode?: string} = {}) {
	const daemon = options.daemon ?? library();
	const view = await mountExplorer(<ExplorerView />, {daemon, platform: fakePlatform(options.platform)});
	if (options.mode) await view.run(({explorer}) => explorer.setViewMode(options.mode as never));
	await waitFor(() => daemon.callsTo('query:files.directory_listing').length > 0, 'the folder listing');
	await settle(4);
	return {view, daemon};
}

const item = (file: File) => document.body.querySelector<HTMLElement>(`[data-file-id="${file.id}"]`)!;
/** The grid puts its mouse handlers on the card inside the draggable wrapper. */
const card = (file: File) => item(file).lastElementChild as HTMLElement;
const listings = (daemon: ReturnType<typeof library>) =>
	daemon.callsTo('query:files.directory_listing') as ListingInput[];

describe('grid view', () => {
	test('lists the folder and counts its items', async () => {
		const {view} = await explore();
		expect(item(photos).textContent).toContain('Photos');
		expect(item(beach).textContent).toContain('beach.jpg');
		expect(item(notes).textContent).toContain('10 B');
		expect(view.text()).toContain('1 folder · 2 files');
	});

	test('asks for the folder sorted by name, folders first, without hidden files', async () => {
		const {daemon} = await explore();
		expect(listings(daemon)[0]).toMatchObject({
			path: laptopPath('/home/user/Documents'),
			include_hidden: false,
			sort_by: 'name',
			sort_direction: 'Asc',
			folders_first: true
		});
	});

	test('a click selects one item and a second click replaces the selection', async () => {
		const {view} = await explore();
		await click(card(beach));
		expect(view.handles().selection.selectedFiles.map(file => file.id)).toEqual([beach.id]);
		await click(card(notes));
		expect(view.handles().selection.selectedFiles.map(file => file.id)).toEqual([notes.id]);
	});

	test('opening a folder navigates into it and lists its content', async () => {
		const {view, daemon} = await explore();
		await doubleClick(card(photos));
		await waitFor(() => item(sunset), 'the subfolder content');
		expect(view.handles().explorer.currentPath).toEqual(laptopPath('/home/user/Documents/Photos'));
		expect(listings(daemon).some(input => 'Physical' in input.path && input.path.Physical.path === '/home/user/Documents/Photos')).toBe(true);
		expect(view.handles().explorer.canGoBack).toBe(true);

		await click(button('Back'));
		await waitFor(() => item(beach), 'the parent folder again');
		expect(view.handles().explorer.currentPath).toEqual(laptopPath('/home/user/Documents'));
	});

	test('opening a file hands its path to the host', async () => {
		const openPathDefault = mock(async (_path: string) => ({status: 'success'}) as never);
		await explore({platform: {openPathDefault} as Partial<Platform>});
		await doubleClick(card(notes));
		await waitFor(() => openPathDefault.mock.calls.length === 1, 'the open request');
		expect(openPathDefault.mock.calls[0]![0]).toBe('/home/user/Documents/notes.txt');
	});

	test('a right click selects the item and shows its menu', async () => {
		const menus = captureMenus();
		const {view} = await explore();
		await contextMenu(card(beach));
		await waitFor(() => menus.menus.length > 0, 'the context menu');
		expect(view.handles().selection.selectedFiles.map(file => file.id)).toEqual([beach.id]);
		expect(menus.labels()).toContain('Image Processing');
		expect(menus.labels()).toContain('Delete');
	});

	test('showing hidden files asks for the listing again with them included', async () => {
		const {view, daemon} = await explore();
		await view.run(({explorer}) => explorer.setViewSettings({showHiddenFiles: true}));
		await waitFor(() => listings(daemon).some(input => input.include_hidden), 'a listing with hidden files');
	});

	test('an empty folder says so', async () => {
		const {view} = await explore({
			daemon: library({'query:files.directory_listing': {files: [], total_count: 0, has_more: false}})
		});
		expect(view.text()).toContain('0 files');
		expect(document.body.querySelectorAll('[data-file-id]')).toHaveLength(0);
	});
});

describe('list view', () => {
	test('shows a row per item with size, date and kind', async () => {
		const {view} = await explore({mode: 'list'});
		await waitForText('Kind');
		expect(item(beach).textContent).toContain('beach.jpg');
		expect(item(beach).textContent).toContain('2 KB');
		expect(item(beach).textContent).toContain('JPG');
		expect(item(photos).textContent).toContain('Folder');
		// A folder that was never totalled shows no size.
		expect(item(photos).textContent).toContain('—');
		expect(view.text()).toContain('NameSizeModifiedKindTags');
	});

	test('a column header sorts the rows by that column, folders still first', async () => {
		await explore({mode: 'list'});
		await waitForText('Kind');
		const order = () =>
			[...document.body.querySelectorAll<HTMLElement>('[data-file-id]')].map(row => row.dataset.fileId);
		expect(order()).toEqual([photos.id, beach.id, notes.id]);

		const header = [...document.body.querySelectorAll<HTMLElement>('[aria-sort]')].find(
			element => element.textContent === 'Size'
		)!;
		await click(header);
		await waitFor(() => header.getAttribute('aria-sort') !== 'none', 'the size column to sort');
		const ascending = header.getAttribute('aria-sort') === 'ascending';
		expect(order()).toEqual(ascending ? [photos.id, notes.id, beach.id] : [photos.id, beach.id, notes.id]);

		await click(header);
		await waitFor(() => header.getAttribute('aria-sort') === (ascending ? 'descending' : 'ascending'), 'the reversed order');
		expect(order()).toEqual(ascending ? [photos.id, beach.id, notes.id] : [photos.id, notes.id, beach.id]);
	});

	test('selection and opening work as in the grid', async () => {
		const {view} = await explore({mode: 'list'});
		await waitForText('Kind');
		await click(item(notes));
		expect(view.handles().selection.selectedFiles.map(file => file.id)).toEqual([notes.id]);
		await doubleClick(item(photos));
		await waitFor(() => item(sunset), 'the subfolder content');
	});
});

describe('column view', () => {
	test('selecting a folder opens its content in the next column', async () => {
		const {daemon} = await explore({mode: 'column'});
		await waitFor(() => item(photos), 'the first column');
		await click(item(photos));
		await waitFor(() => item(sunset), 'the second column');
		expect(item(beach)).not.toBeNull();
		expect(listings(daemon).some(input => 'Physical' in input.path && input.path.Physical.path === '/home/user/Documents/Photos')).toBe(true);
	});
});

describe('media view', () => {
	test('a folder without media says so', async () => {
		const {view} = await explore({
			mode: 'media',
			daemon: library({'query:files.media_listing': {files: [], total_count: 0, has_more: false}})
		});
		await waitForText('No media files found');
		expect(view.text()).toContain('No images or videos in this location');
	});
});
