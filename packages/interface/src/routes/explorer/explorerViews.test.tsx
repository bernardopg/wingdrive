import type { DirectoryListingInput, File, FileSearchInput, SearchStartInput } from '@wingdrive/ts-client';
import { afterEach, beforeEach, describe, expect, mock, test } from 'bun:test';
import { laptopPath, mountExplorer } from '../../__tests__/explorerHarness';
import { deviceFixture, locationFixture } from '../../__tests__/fixtures';
import { act, button, byRole, captureMenus, cleanup, click, contextMenu, doubleClick, everyFormat, fakeDaemon, fakeLayout, fakePlatform, fileFixture, press, settle, type as typeText, waitFor, waitForText, type Answer } from '../../__tests__/harness';
import type { Platform } from '../../contexts/PlatformContext';
import type { ViewMode } from './context';


const {ExplorerView} = await import('./ExplorerView');
const {SizeView, SIZE_VIEW_LAYER_ID} = await import('./views/SizeView/SizeView');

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

/** A daemon with two folders: Documents (a folder and two files) and Documents/Photos. */
function library(extra: Record<string, Answer> = {}) {
	const tree: Record<string, File[]> = {
		'/home/user/Documents': [photos, beach, notes],
		'/home/user/Documents/Photos': [sunset]
	};
	return fakeDaemon({
		'query:jobs.list': {jobs: []},
		'query:media.formats': everyFormat,
		'query:devices.list': [deviceFixture()],
		'query:locations.list': {locations: [locationFixture()]},
		'query:volumes.list': {volumes: []},
		'query:wings.list': {wings: []},
		'query:files.templates': {templates: []},
		'query:files.vcs_status': {entries: []},
		'query:files.directory_listing': (input: unknown) => {
			const {path} = input as DirectoryListingInput;
			const files = ('Physical' in path ? tree[path.Physical.path] : undefined) ?? [];
			return {files, total_count: files.length, has_more: false};
		},
		...extra
	});
}

async function explore(options: {daemon?: ReturnType<typeof library>; platform?: Partial<Platform>; mode?: ViewMode} = {}) {
	const daemon = options.daemon ?? library();
	const view = await mountExplorer(<ExplorerView />, {daemon, platform: fakePlatform(options.platform)});
	const {mode} = options;
	if (mode) await view.run(({explorer}) => explorer.setViewMode(mode));
	await waitFor(() => daemon.callsTo('query:files.directory_listing').length > 0, 'the folder listing');
	await settle(4);
	return {view, daemon};
}

// The layout fixture gives each toolbar item the entire window width.
async function openTool(name: string) {
	await click(button('More'));
	await click(byRole('menuitem', name));
}

const item = (file: File) => document.body.querySelector<HTMLElement>(`[data-file-id="${file.id}"]`)!;
/** The grid puts its mouse handlers on the card inside the draggable wrapper. */
const card = (file: File) => item(file).lastElementChild as HTMLElement;
const listings = (daemon: ReturnType<typeof library>) =>
	daemon.callsTo('query:files.directory_listing') as DirectoryListingInput[];

describe('size view', () => {
	test('draws nonempty files and folders, and updates the selected bubbles', async () => {
		const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
		const prototype = Object.getPrototypeOf(svg);
		const saved = ['clientWidth', 'clientHeight'].map(name => Object.getOwnPropertyDescriptor(prototype, name));
		const layer = document.createElement('div');
		layer.id = SIZE_VIEW_LAYER_ID;
		document.body.append(layer);
		Object.defineProperties(prototype, {
			clientWidth: {configurable: true, get: () => 1200},
			clientHeight: {configurable: true, get: () => 800}
		});
		try {
			const empty = at('/home/user/Documents/empty.txt', {name: 'empty', extension: 'txt', size: 0});
			const view = await mountExplorer(<SizeView />, {
				daemon: library({
					'query:files.directory_listing': {files: [photos, beach, notes, empty], total_count: 4, has_more: false}
				})
			});
			const circle = (file: File) => document.querySelector<SVGCircleElement>(
				`#size-view-layer circle[data-file-id="${file.id}"]`
			);
			const photoCircle = await waitFor(() => circle(photos), 'the Photos bubble');
			const beachCircle = circle(beach)!;
			const notesCircle = circle(notes)!;
			expect(Number(beachCircle.getAttribute('r'))).toBeGreaterThan(Number(notesCircle.getAttribute('r')));
			expect(Number(photoCircle.getAttribute('r'))).toBeGreaterThan(0);
			expect(circle(empty)).toBeNull();
			await act(async () => {
				beachCircle.dispatchEvent(new MouseEvent('click', {bubbles: true, shiftKey: true}));
				notesCircle.dispatchEvent(new MouseEvent('click', {bubbles: true, shiftKey: true}));
			});
			expect(view.handles().selection.selectedFiles.map(file => file.id)).toEqual([beach.id, notes.id]);
			expect(beachCircle.getAttribute('stroke-width')).not.toBe('0');
			expect(button('Zoom In')).toBeTruthy();
			expect(button('Zoom Out')).toBeTruthy();
		} finally {
			layer.remove();
			for (const [index, name] of ['clientWidth', 'clientHeight'].entries()) {
				const descriptor = saved[index];
				if (descriptor) Object.defineProperty(prototype, name, descriptor);
				else Reflect.deleteProperty(prototype, name);
			}
		}
	}, 15_000);
});

describe('search toolbar', () => {
	test.each(['folder', 'library'])('ignores late files and facets after a %s change', async (change) => {
		let finish!: (page: unknown) => void;
		const cold = new Promise((resolve) => { finish = resolve; });
		const daemon = library({
			'action:search.start.input': {query_id: 'cold'},
			'action:search.cancel.input': {},
			'query:search.results': () => cold
		});
		const {view} = await explore({daemon});
		await view.run(({explorer}) => explorer.enterSearchMode('beach', 'folder'));
		await waitFor(() => daemon.callsTo('query:search.results').length > 0, 'cold receipt');
		if (change === 'library') {
			await act(async () => { await daemon.client.switchToLibrary('library-2'); });
		} else {
			await click(button('Cancel search'));
			await waitFor(() => item(photos), 'folder listing');
			await doubleClick(card(photos));
			await waitFor(() => item(sunset), 'subfolder');
		}
		await waitFor(() => daemon.callsTo('action:search.cancel.input').length > 0, 'cancellation');
		expect(daemon.callsTo('action:search.cancel.input')[0]).toEqual({query_id: 'cold'});
		daemon.answer('action:search.start.input', {query_id: 'warm'});
		daemon.answer('query:search.results', {phase: 'Complete', revision: 1, output: {
			files: [notes], total_found: 1, facets: {file_types: {txt: 1}}
		}});
		await view.run(({explorer}) => explorer.enterSearchMode('notes', 'folder'));
		await waitForText('1 result');
		await act(async () => { finish({phase: 'Complete', revision: 2, output: {
			files: [beach], total_found: 99, facets: {file_types: {jpg: 99}}
		}}); });
		await click(button('Filters'));
		expect(document.body.textContent).toContain('notes.txt');
		expect(document.body.textContent).not.toContain('beach.jpg');
		expect(document.body.textContent).not.toContain('99 results');
		expect(document.body.textContent).not.toContain('.jpg');
	}, 15000);

	test('updates the search scope and filter arguments through accessible controls', async () => {
		const daemon = library({
			'action:search.start.input': {query_id: 'search-1', job_id: 'job-1'},
			'query:search.results': {phase: 'Complete', revision: 2, output: {
				files: [beach], total_found: 1,
				facets: {file_types: {jpg: 4, txt: 1}, kinds: {image: 4}, size_ranges: {'< 1 KB': 1}, date_ranges: {Today: 1}}}
			}
		});
		const {view} = await explore({daemon});
		const searchCalls = () => (daemon.callsTo('action:search.start.input') as SearchStartInput[]).map(input => input.search);
		await view.run(({explorer}) => explorer.enterSearchMode('beach', 'folder'));
		await waitForText('1 result');
		expect(button('This Folder').getAttribute('aria-pressed')).toBe('true');
		await click(button('Library'));
		expect(button('Library').getAttribute('aria-pressed')).toBe('true');
		await waitFor(() => searchCalls().at(-1)?.scope === 'Library', 'the library-wide query');

		await click(button('Filters'));
		expect(button('Filters').getAttribute('aria-expanded')).toBe('true');
		expect(byRole('group', 'Extension').textContent).toContain('.jpg');
		await click(button(/^Images/));
		await click(button(/^\.jpg/));
		await click(button(/^Under 1 KB/));
		await click(button(/^Past day/i));
		await click(button('Include hidden files'));
		expect(button('Filters (5)').getAttribute('aria-expanded')).toBe('true');
		await waitFor(() => searchCalls().at(-1)?.filters?.include_hidden === true, 'the filtered request');
		expect(searchCalls().at(-1)?.filters).toMatchObject({
			content_types: ['image'], file_types: ['jpg'],
			size_range: {min: null, max: 1023}, date_range: {field: 'ModifiedAt', start: expect.any(String)}, include_hidden: true
		});
		await click(button('Clear filters'));
		expect(button('Filters').getAttribute('aria-expanded')).toBe('true');
		await click(button('Clear Search'));
		expect(view.handles().explorer.mode.type).toBe('browse');
	}, 15_000);
});

describe('filtered view', () => {
	test('asks the daemon for the order of the chosen column, in both directions', async () => {
		const daemon = library({'query:search.files': {files: [beach, notes], total_found: 2}});
		const {view} = await explore({daemon});
		const orders = () => (daemon.callsTo('query:search.files') as FileSearchInput[]).map(input => input.sort);
		await view.run(({explorer}) => explorer.enterFilteredMode({favorite: true} as FileSearchInput['filters'], 'Favorites'));
		await waitFor(() => orders().at(-1)?.field === 'Name', 'the order by name');
		await view.run(({explorer}) => explorer.setSortBy('type'));
		await waitFor(() => orders().at(-1)?.field === 'Type', 'the order by type');
		expect(orders().at(-1)).toEqual({field: 'Type', direction: 'Asc'});
		await view.run(({explorer}) => explorer.setSortBy('type'));
		await waitFor(() => orders().at(-1)?.direction === 'Desc', 'the reversed order');
		expect(orders().at(-1)).toEqual({field: 'Type', direction: 'Desc'});
		// The order is remembered for the folder, which later tests open too.
		await view.run(({explorer}) => explorer.setSortBy('name'));
	});
});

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

	test('a folder without an index shows the media of its listing', async () => {
		await explore({
			mode: 'media',
			daemon: library({
				'query:files.media_listing': () => {
					throw new Error("Directory '/home/user/Documents' has not been indexed yet.");
				}
			})
		});
		await waitFor(() => item(beach), 'the image of the folder listing');
		expect(item(notes)).toBeNull();
		expect(item(photos)).toBeNull();
	});
});

test('the collection editor saves selected entry UUIDs without touching the file',async()=>{
	const daemon=library({
		'query:search.workspace':{library_id:'library-1',version:1,revision:0,recent:[],history_limit:0,saved:[],collections:[]},
		'action:search.save_workspace.input':1
	});
	await explore({daemon});
	await click(card(beach));
	await openTool('Searches and collections');
	await waitForText('Create collection with 1 item');
	await typeText(document.querySelector('input[aria-label="Collection name"]')!,'Trips');
	await click(button('Create collection with 1 item'));
	await waitFor(()=>daemon.callsTo('action:search.save_workspace.input').length===1,'collection update');
	expect(daemon.callsTo('action:search.save_workspace.input')[0]).toMatchObject({collections:[{name:'Trips',members:[beach.id]}]});
});

test('a missing saved scope cannot dispatch a library-wide search', async () => {
	const daemon = library({
		'query:search.workspace': {
			library_id:'library-1',version:1,revision:1,recent:[],history_limit:0,collections:[],
			saved:[{name:'Receipts',text:'invoice',root:laptopPath('/missing'),location_id:'removed',folder:true,sort_by:'name',direction:'Asc',filters:{},semantic:false,by_topic:false}]
		}
	});
	await explore({daemon});
	await openTool('Searches and collections');
	await waitForText('Receipts');
	await click(button(/Receipts/));
	await waitForText('Check the search');
	expect(daemon.callsTo('action:search.start.input')).toHaveLength(0);
});

test('restoring a saved query pins its folder and uses its filters and ordering',async()=>{
	const loc=locationFixture({is_available:true});
	const daemon=library({
		'query:locations.list':{locations:[loc]},
		'query:search.workspace': {
			library_id:'library-1',version:1,revision:1,recent:[],history_limit:0,collections:[],
			saved:[{name:'Travel',text:'beach kind:image',root:loc.wing_path,location_id:loc.id,folder:true,sort_by:'size',direction:'Desc',filters:{file_types:['jpg']},semantic:false,by_topic:false}]
		},
		'action:search.start.input':{query_id:'restored'},
		'query:search.results':{phase:'Complete',revision:1,output:{files:[beach],total_found:1,facets:{file_types:{jpg:1}}}}
	});
	await explore({daemon});
	await openTool('Searches and collections');
	await waitForText('Travel');
	await click(button(/Travel/));
	await waitForText('1 result');
	expect(daemon.callsTo('action:search.start.input').at(-1)).toMatchObject({
		search:{query:'beach',scope:{Path:{path:loc.wing_path}},sort:{field:'Size',direction:'Desc'},filters:{file_types:['jpg'],content_types:['image']}}
	});
});

test.each([0,5])('only Enter commits history with a retention limit of %i',async limit=>{
	const daemon=library({
		'query:search.workspace':{library_id:'library-1',version:1,revision:1,recent:[],history_limit:limit,saved:[],collections:[]},
		'action:search.save_workspace.input':2,
		'action:search.start.input':{query_id:'history'},
		'query:search.results':{phase:'Complete',revision:1,output:{files:[],total_found:0,facets:{}}}
	});
	await explore({daemon});
	await click(button('Search'));
	const input=await waitFor(()=>document.querySelector<HTMLInputElement>('[data-search-open] input'),'search field');
	await typeText(input,'marker');
	expect(daemon.callsTo('action:search.save_workspace.input')).toHaveLength(0);
	await press(input,'Enter');
	await waitFor(()=>daemon.callsTo('query:search.workspace').length,'history preference');
	await settle(3);
	const writes=daemon.callsTo('action:search.save_workspace.input');
	expect(writes).toHaveLength(limit?1:0);
	if(limit)expect(writes[0]).toMatchObject({recent:['marker'],library_id:'library-1'});
});
for (const remove of [false, true]) {
	test(`mirror approval keeps the daemon plan and requires opt-in for removal (${remove})`, async () => {
		const state = {
			library_id: 'library-1',
			mirrors: [{
				id: 'pair', source: '/a', target: '/b', generation: 3, enabled: true,
				plan: 'shared-plan', running: false, history: [],
				summary: {bytes_to_copy: 5, bytes_to_retain: 3, replacements: 1, removals: 1, conflicts: 0,
					operations: [{path: 'old.txt', change: 'Remove', previous_bytes: 3, bytes: 0}]}
			}]
		};
		const daemon = library({'query:sync.mirrors': state, 'action:sync.mirror.input': state});
		await explore({daemon});
		await openTool('Folder mirrors');
		await waitForText('shared-plan');
		expect(document.body.textContent).toContain('old.txt');
		expect(daemon.callsTo('action:sync.mirror.input')).toHaveLength(0);
		const options = document.querySelectorAll<HTMLInputElement>('section[aria-label="Folder mirrors"] input[type=checkbox]');
		expect(button('Copy and keep extra files').hasAttribute('disabled')).toBe(true);
		await click(options[0]!);
		if (remove) await click(options[1]!);
		await click(button(remove ? 'Copy and remove reviewed extras' : 'Copy and keep extra files'));
		await waitFor(() => daemon.callsTo('action:sync.mirror.input').length === 1, 'approval');
		expect(daemon.callsTo('action:sync.mirror.input')[0]).toEqual({
			library_id: 'library-1', command: {Confirm: {id: 'pair', plan: 'shared-plan', remove}}
		});
	});
}

test('mirror status reconstructs progress and targets the active plan for cancellation', async () => {
	const state = {
		library_id: 'library-1',
		mirrors: [{
			id: 'pair', source: '/local/photos', target: '/backup/photos', generation: 1, enabled: true,
			plan: 'running-plan', running: true, completed: 2, total: 5, history: []
		}]
	};
	const daemon = library({'query:sync.mirrors': state, 'action:sync.mirror.input': state});
	await explore({daemon});
	await openTool('Folder mirrors');
	await waitForText('running-plan');
	const endpoints = document.querySelector('.explorer-dialog .direction');
	expect(endpoints?.textContent).toContain('/local/photos');
	expect(endpoints?.textContent).toContain('/backup/photos');
	const progress = document.querySelector('section[aria-label="Folder mirrors"] progress');
	expect(progress?.getAttribute('value')).toBe('2');
	expect(progress?.getAttribute('max')).toBe('5');
	expect(document.body.textContent).not.toContain('Copy and keep extra files');
	await click(button('Cancel'));
	await waitFor(() => daemon.callsTo('action:sync.mirror.input').length === 1, 'cancel');
	expect(daemon.callsTo('action:sync.mirror.input')[0]).toEqual({
		library_id: 'library-1', command: {Cancel: {id: 'pair', plan: 'running-plan'}}
	});
});

test('a verified mirror can opt into new-file scheduling without granting cleanup', async () => {
	const state = {
		library_id: 'library-1',
		mirrors: [{
			id: 'pair', source: '/a', target: '/b', generation: 1, enabled: true,
			running: false, verified_bytes: 18, policy: {minutes: 0, conflicts: []},
			history: [{generation: 1, status: 'verified', started: '2026-12-20T12:00:00Z',
				copied: 1, removed: 0, bytes: 18, elapsed_ms: 500}]
		}]
	};
	const daemon = library({'query:sync.mirrors': state, 'action:sync.mirror.input': state});
	await explore({daemon});
	await openTool('Folder mirrors');
	await waitForText('Schedule new files');
	expect(daemon.callsTo('action:sync.mirror.input')).toHaveLength(0);
	await click(button('Save schedule'));
	await waitFor(() => daemon.callsTo('action:sync.mirror.input').length === 1, 'schedule');
	expect(daemon.callsTo('action:sync.mirror.input')[0]).toEqual({
		library_id: 'library-1', command: {Schedule: {id: 'pair', minutes: 15}}
	});
});

test('a conflict preview displays both digests and the unique retention path', async () => {
	const state = {
		library_id: 'library-1',
		mirrors: [{
			id: 'pair', source: '/a', target: '/b', generation: 1, enabled: true,
			running: false, verified_bytes: 18, history: [], plan: 'current',
			policy: {minutes: 15, conflicts: [{path: 'both.txt', source: 'abc123', target: 'def456', slot: 3}]},
			summary: {bytes_to_copy: 4, bytes_to_retain: 7, replacements: 1, removals: 0, conflicts: 0,
				operations: [{path: 'both.txt', change: 'Replace', previous_bytes: 7, bytes: 4}]}
		}]
	};
	const daemon = library({'query:sync.mirrors': state, 'action:sync.mirror.input': state});
	await explore({daemon});
	await openTool('Folder mirrors');
	await waitForText('abc123');
	expect(document.body.textContent).toContain('def456');
	expect(document.body.textContent).toContain('.wing-undo-mirror-current/old-3');
	expect(button('Copy and keep extra files').hasAttribute('disabled')).toBe(true);
	await click(button('Cancel'));
	await waitFor(() => daemon.callsTo('action:sync.mirror.input').length === 1, 'discard preview');
	expect(daemon.callsTo('action:sync.mirror.input')[0]).toEqual({
		library_id: 'library-1', command: {Cancel: {id: 'pair', plan: 'current'}}
	});
});
