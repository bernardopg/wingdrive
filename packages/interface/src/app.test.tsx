import {afterEach, describe, expect, mock, spyOn, test} from 'bun:test';
import type {
	FileSearchInput,
	RedundancySummaryOutput,
	SearchFilters,
	SearchSourcesOutput,
	SearchStartInput,
	SourceInfo,
	SourceItem,
	SourceSearchHit,
	VolumeRedundancySummary
} from '@wingdrive/ts-client';
import {allByRole, button, byText, cleanup, click, fileFixture, run, type, waitFor, waitForText} from './__tests__/harness';
import {mountApp, wingLayoutFixture} from './__tests__/appHarness';
import {DEVICES, LIBRARY, libraryAccess, REQUESTS} from './__tests__/accessFixtures';
import {deviceFixture, locationFixture} from './__tests__/fixtures';
import {deriveTitleFromPath} from './components/TabManager/deriveTitle';
import type {Platform} from './contexts/PlatformContext';

afterEach(cleanup);

const searchResult = (files: ReturnType<typeof fileFixture>[]) => ({
	files,
	results: [],
	total_found: files.length,
	search_id: 'search-1',
	facets: {},
	suggestions: [],
	pagination: {current_page: 1, total_pages: 1, has_next: false, has_previous: false, limit: 100, offset: 0},
	execution_time_ms: 1,
	index_type: 'Persistent',
	available_filters: []
});

describe('sidebar', () => {
	test('shows the fixed items and the locations, devices and tags of the library', async () => {
		const app = await mountApp({
			answers: {
				'query:locations.list': {locations: [locationFixture(), locationFixture({id: 'location-music', name: 'Music'})]},
				'query:devices.list': [
					deviceFixture(),
					deviceFixture({id: 'device-homelab', slug: 'homelab', name: 'Homelab', is_current: false, is_paired: true, is_connected: true})
				],
				'query:tags.search': {tags: []}
			}
		});
		await waitForText('Music');
		const sidebar = app.text();
		for (const label of ['Overview', 'Recents', 'Favorites', 'File Kinds', 'Locations', 'Documents', 'Music', 'Devices', 'Work laptop', 'Homelab', 'No tags yet']) {
			expect(sidebar).toContain(label);
		}
	});

	test('the fixed items and the footer buttons navigate', async () => {
		const app = await mountApp({answers: {'query:search.files': searchResult([]), 'query:trash.list': {items: [], supported: true}}});
		await click(button('File Kinds'));
		await waitFor(() => app.url() === '/file-kinds', 'the file kinds route');
		await click(button('Trash'));
		await waitFor(() => app.url() === '/trash', 'the trash route');
		await waitForText('The trash is empty.');
		await click(button('Job Manager'));
		await waitFor(() => allByRole('button', 'Job Manager').length > 0, 'the job popover');
	});

	test('what waits for an answer has an entry, also when the sidebar is hidden', async () => {
		const app = await mountApp({
			answers: {[LIBRARY]: libraryAccess(), [DEVICES]: [], [REQUESTS]: [], 'query:network.wingdrop.incoming': []}
		});
		await waitForText('Waiting for your answer');
		expect(allByRole('button', 'Waiting for your answer: 1 question')).toHaveLength(1);
		await click(button('Sidebar'));
		await waitFor(() => !app.text().includes('Recents'), 'the sidebar to hide');
		await waitFor(() => allByRole('button', 'Waiting for your answer: 1 question').length === 1, 'the entry in the top bar');
		await click(button('Waiting for your answer: 1 question'));
		await waitForText('Who manages “Photos”?');
		await click(button('Not now'));
		// The app remembers the sidebar.
		await click(button('Sidebar'));
		await waitForText('Recents');
	});

	test('a location opens its folder in the explorer', async () => {
		const app = await mountApp({
			answers: {'query:files.directory_listing': {files: [fileFixture({name: 'budget', extension: 'pdf'})], total_count: 1, has_more: false}}
		});
		await waitForText('Locations');
		const location = allByRole('button').find(element => element.textContent?.trim() === 'Documents')!;
		await click(location);
		await waitFor(() => app.url().startsWith('/explorer'), 'the explorer route');
		await waitForText('budget.pdf');
		expect(decodeURIComponent(app.url())).toContain('/home/user/Documents');
	});
});

describe('the overview top bar', () => {
	test('Library Settings opens the page of the library: a window on the desktop, a tab in the browser', async () => {
		const showWindow = mock(async (_window: unknown) => {});
		await mountApp({platform: {showWindow} as unknown as Partial<Platform>});
		const openMenu = async () => {
			await waitFor(() => allByRole('button', 'Home').length > 0, 'the library switcher');
			await click(button('Home'));
			await click(button('Library Settings'));
		};
		await openMenu();
		expect(showWindow.mock.calls).toEqual([[{type: 'Settings', page: 'library'}]]);
		await waitFor(() => allByRole('button', 'Library Settings').length === 0, 'the menu to close');
		cleanup();

		const open = spyOn(window, 'open').mockImplementation(() => null);
		await mountApp();
		await openMenu();
		expect(open.mock.calls).toEqual([['/settings/library', '_blank']]);
		open.mockRestore();
	});

	test('the magnifier searches the whole library, and a folder ends the search', async () => {
		const app = await mountApp({
			answers: {
				'action:search.start.input': {query_id: 'search-1', job_id: 'job-1'},
				'query:search.results': {phase: 'Complete', revision: 1, output: searchResult([fileFixture({name: 'beach', extension: 'jpg'})])},
				'query:files.directory_listing': {files: [fileFixture({name: 'budget', extension: 'pdf'})], total_count: 1, has_more: false}
			}
		});
		const field = () => document.querySelector<HTMLInputElement>('[data-search-open] input');
		const searches = () => (app.daemon.callsTo('action:search.start.input') as SearchStartInput[]).map(({search}) => [search.query, search.scope]);
		await click(button('Search'));
		await waitFor(() => app.url() === '/search', 'the search page');
		await waitFor(() => field() !== null && document.activeElement === field(), 'the cursor in the field');
		await waitForText('Type at least 2 characters');

		// One letter is no search yet, and it must stay in the field.
		await type(field()!, 'b');
		expect(field()!.value).toBe('b');
		await type(field()!, 'beach');
		await waitForText('beach.jpg');
		expect(searches()).toEqual([['beach', 'Library']]);

		await click(button('Clear Search'));
		await waitForText('Type at least 2 characters');
		expect(app.url()).toBe('/search');

		await click(allByRole('button').find((element) => element.textContent?.trim() === 'Documents')!);
		await waitForText('budget.pdf');
		expect(field()).toBeNull();
		expect(app.text()).not.toContain('Type at least 2 characters');
	});
});

describe('the sync monitor', () => {
	test('has one button in its header, which changes what the monitor lists', async () => {
		await mountApp({
			answers: {
				'query:sync.activity': {
					currentState: 'Ready',
					peers: [{
						deviceId: 'device-homelab', deviceName: 'Homelab', isOnline: true, lastSeen: '2026-01-01T00:00:00Z',
						entriesReceived: 3, bytesReceived: 0, bytesSent: 0, watermarkLagMs: null
					}],
					errorCount: 0
				}
			}
		});
		await click(button('Sync Monitor'));
		await waitForText('Homelab');
		const header = byText('1 peer online').parentElement!;
		expect([...header.querySelectorAll('button')].map((element) => element.title)).toEqual(['Show activity feed']);
		await click(button('Show activity feed'));
		await waitForText('No recent activity');
	});
});

describe('lost events', () => {
	// The daemon sends "Refresh" when it lost some. It is a string, and handlers threw on it.
	test('every query on the screen is read again, and no handler fails', async () => {
		const app = await mountApp();
		await waitForText('Locations');
		await waitFor(() => app.daemon.callsTo('query:jobs.list').length > 0, 'the first reads');
		const reads = ['query:config.app.get', 'query:sync.activity', 'query:jobs.list', 'query:locations.list', 'query:libraries.list'];
		const before = new Map(reads.map((method) => [method, app.daemon.callsTo(method).length]));
		await run(() => app.daemon.emit('Refresh'));
		for (const method of reads) {
			await waitFor(() => app.daemon.callsTo(method).length > before.get(method)!, `another read of ${method}`, 3000);
		}
	});
});

describe('file kinds', () => {
	test('lists each kind with its count and opens the files of a kind', async () => {
		const app = await mountApp({
			url: '/file-kinds',
			answers: {
				'query:files.content_kind_stats': {
					stats: [
						{kind: 'image', name: 'Image', file_count: 1200, browsed_count: 0},
						{kind: 'video', name: 'Video', file_count: 34, browsed_count: 0},
						{kind: 'code', name: 'Code', file_count: 0, browsed_count: 0}
					],
					total_files: 1234
				},
				'query:search.files': searchResult([fileFixture({name: 'beach', extension: 'jpg', content_kind: 'image'})])
			}
		});
		await waitForText('1.2KTotal Files');
		expect(app.text()).toContain('Image1.2K files');
		expect(app.text()).toContain('Video34 files');
		await click(byText('Image').closest('button') ?? byText('Image'));
		await waitFor(() => app.url() === '/file-kinds/Image', 'the files of the kind');
		await waitFor(() => app.daemon.callsTo('query:search.files').length > 0, 'the search for that kind');
		expect(JSON.stringify(app.daemon.callsTo('query:search.files')[0])).toMatch(/image/i);
	});

	test('an empty library explains how to get files indexed', async () => {
		const app = await mountApp({
			url: '/file-kinds',
			answers: {'query:files.content_kind_stats': {stats: [], total_files: 0}}
		});
		await waitForText('No indexed files yet');
		expect(app.text()).toContain('Add a folder as a Location');
	});
});

describe('jobs', () => {
	const job = (overrides: Record<string, unknown>) => ({
		id: 'job-1',
		name: 'indexer',
		device_id: 'device-laptop',
		status: 'completed',
		progress: 1,
		action_type: null,
		action_context: null,
		created_at: '2026-03-01T10:00:00Z',
		started_at: '2026-03-01T10:00:00Z',
		completed_at: '2026-03-01T10:05:00Z',
		...overrides
	});

	test('counts the jobs and shows each with its status', async () => {
		const app = await mountApp({
			url: '/jobs',
			answers: {
				'query:jobs.list': {
					jobs: [job({}), job({id: 'job-2', name: 'thumbnail', status: 'failed', completed_at: '2026-03-01T10:01:00Z'})]
				}
			}
		});
		await waitForText('2 total');
		expect(app.text()).not.toContain('No jobs found');
	});

	test('says so when there are none', async () => {
		const app = await mountApp({url: '/jobs'});
		await waitForText('No jobs found');
		expect(app.text()).toContain('0 total');
	});
});

describe('redundancy', () => {
	const GIB = 1024 ** 3;
	const volume = (overrides: Partial<VolumeRedundancySummary>): VolumeRedundancySummary => ({
		volume_uuid: 'volume-root',
		display_name: 'System',
		is_online: true,
		last_seen_at: '2026-12-26T00:00:00Z',
		physical_disk: 'disk-a',
		total_bytes: 100 * GIB,
		total_file_count: 10000,
		at_risk_bytes: 40 * GIB,
		at_risk_file_count: 4000,
		redundant_bytes: 30 * GIB,
		redundant_file_count: 3000,
		offline_copy_bytes: 15 * GIB,
		offline_copy_file_count: 1500,
		unknown_disk_bytes: 10 * GIB,
		unknown_disk_file_count: 1000,
		unhashed_bytes: 5 * GIB,
		unhashed_file_count: 500,
		...overrides
	});
	const empty = {
		total_bytes: 0,
		total_file_count: 0,
		at_risk_bytes: 0,
		at_risk_file_count: 0,
		redundant_bytes: 0,
		redundant_file_count: 0,
		offline_copy_bytes: 0,
		offline_copy_file_count: 0,
		unknown_disk_bytes: 0,
		unknown_disk_file_count: 0,
		unhashed_bytes: 0,
		unhashed_file_count: 0
	};
	const summary: RedundancySummaryOutput = {
		volumes: [
			volume({}),
			volume({...empty, volume_uuid: 'volume-data', display_name: 'Data', total_file_count: 1, at_risk_bytes: 7, at_risk_file_count: 1, total_bytes: 7}),
			volume({...empty, volume_uuid: 'volume-usb', display_name: 'USB', physical_disk: null, is_online: false})
		],
		library_totals: {
			total_unique_content_bytes: 95 * GIB,
			total_at_risk_bytes: 40 * GIB,
			total_redundant_bytes: 30 * GIB,
			total_offline_copy_bytes: 15 * GIB,
			total_unknown_disk_bytes: 10 * GIB,
			total_unhashed_bytes: 5 * GIB,
			at_risk_file_count: 4001,
			redundant_file_count: 3000,
			offline_copy_file_count: 1500,
			unknown_disk_file_count: 1000,
			unhashed_file_count: 500,
			total_file_count: 10001,
			files_without_volume: 12,
			replication_score: 0.3
		}
	};
	const searches = (app: Awaited<ReturnType<typeof mountApp>>) =>
		app.daemon.callsTo('query:search.files') as FileSearchInput[];

	test('keeps what is proven apart from what is not, for the library and each volume', async () => {
		const app = await mountApp({url: '/redundancy', answers: {'query:redundancy.summary': summary}});
		await waitForText('Per-Volume Breakdown');
		const page = app.text();
		for (const text of [
			'30%',
			'30.0 GB on two or more connected disks',
			'15.0 GB with the second copy on a disconnected disk',
			'10.0 GB on volumes that may share a disk',
			'40.0 GB at risk (one disk)',
			'5.0 GB not hashed, so copies are unknown',
			'95.0 GB unique content total',
			'4,001 files at risk',
			'12 files belong to volumes that left the library',
			'Same disk as Data',
			'Same disk as System',
			'Physical disk unknown',
			'Disconnected, last seen on'
		]) {
			expect(page).toContain(text);
		}
		expect(page).not.toContain('Loading redundancy data');
	});

	test('a library without doubts only shows the two numbers that every library has', async () => {
		const {library_totals: totals} = summary;
		const app = await mountApp({
			url: '/redundancy',
			answers: {
				'query:redundancy.summary': {
					volumes: [],
					library_totals: {
						...totals,
						redundant_file_count: 0,
						offline_copy_file_count: 0,
						unknown_disk_file_count: 0,
						unhashed_file_count: 0,
						files_without_volume: 0,
						replication_score: 0.999
					}
				}
			}
		});
		await waitForText('No volumes with indexed content found');
		expect(app.text()).toContain('99%');
		expect(app.text()).toContain('on two or more connected disks');
		expect(app.text()).not.toContain('disconnected disk');
		expect(app.text()).not.toContain('left the library');
	});

	test('each number opens the files that it counts', async () => {
		const app = await mountApp({
			url: '/redundancy',
			answers: {'query:redundancy.summary': summary, 'query:search.files': searchResult([fileFixture({name: 'tax return'})])}
		});
		await waitForText('Per-Volume Breakdown');
		await click(button(/with the second copy on a disconnected disk/));
		await waitForText('tax return');
		expect(app.url()).toBe('/redundancy/at-risk?status=OfflineCopy');
		expect(app.text()).toContain('Files with an Offline Copy');
		expect(deriveTitleFromPath('/redundancy/at-risk', '?status=OfflineCopy')).toBe('Files with an Offline Copy');
		expect(searches(app).at(-1)?.filters).toEqual({redundancy: ['OfflineCopy'], volumes: null});

		await click(button('Back to Redundancy'));
		await waitForText('Per-Volume Breakdown');
		await click(button(/^Not hashed/));
		await waitFor(() => app.url() === '/redundancy/at-risk?status=Unhashed&volume=volume-root', 'the unhashed files');
		await waitFor(
			() => searches(app).at(-1)?.filters.redundancy?.[0] === 'Unhashed',
			'the files stored on that volume and not their copies elsewhere'
		);
		expect(searches(app).at(-1)?.filters).toEqual({redundancy: ['Unhashed'], volumes: ['volume-root']});
	});

	test('a failed summary says so instead of loading forever', async () => {
		const app = await mountApp({
			url: '/redundancy',
			answers: {
				'query:redundancy.summary': () => {
					throw new Error('the library is locked');
				}
			}
		});
		await waitForText('Could not load redundancy data: ');
		expect(app.text()).toContain('the library is locked');
	});

	test('an address from before the statuses keeps its meaning', async () => {
		const app = await mountApp({
			url: '/redundancy/at-risk?volume=volume-root&at_risk=false',
			answers: {'query:search.files': searchResult([])}
		});
		await waitFor(() => searches(app).length > 0, 'the search');
		expect(searches(app).at(-1)?.filters).toEqual({redundancy: ['Redundant'], volumes: ['volume-root']});
		expect(app.text()).toContain('Redundant Files');
	});

	test('a long list is read in pages, in the order the person chose', async () => {
		const app = await mountApp({
			url: '/redundancy/at-risk',
			answers: {
				'query:search.files': (input: unknown) => {
					const {offset} = (input as FileSearchInput).pagination;
					return {...searchResult([fileFixture({id: `file-${offset}`, name: `from ${offset}`})]), total_found: 2300};
				}
			}
		});
		await waitForText('from 0');
		await waitFor(() => searches(app).at(-1)?.sort.field === 'Size', 'the largest files first');
		expect(searches(app).at(-1)?.sort).toEqual({field: 'Size', direction: 'Desc'});
		expect(app.text()).toContain('Page 1');
		expect(app.text()).toContain('2,300 files');

		await click(button('Next'));
		await waitForText('from 1000');
		await click(button('Next'));
		await waitForText('from 2000');
		expect(button('Next').hasAttribute('disabled')).toBe(true);
		await click(button('Previous'));
		await waitForText('from 1000');

		// Another list starts at its first page.
		await click(button('Back to Redundancy'));
		await waitFor(() => app.url() === '/redundancy', 'the dashboard');
	});

	test('the sidebar opens the dashboard', async () => {
		const layout = wingLayoutFixture();
		const [first] = layout.wing_items;
		const app = await mountApp({
			answers: {
				'query:wings.get_layout': {...layout, wing_items: [{...first, id: 'item-redundancy', item_type: 'Redundancy'}]},
				'query:redundancy.summary': summary
			}
		});
		await waitFor(() => allByRole('button', 'Redundancy').length > 0, 'the sidebar item');
		await click(button('Redundancy'));
		await waitForText('Per-Volume Breakdown');
		expect(app.url()).toBe('/redundancy');
	});

	test('comparing lists the files on the two volumes and says when they share a disk', async () => {
		const app = await mountApp({
			url: '/redundancy/compare',
			answers: {'query:redundancy.summary': summary, 'query:search.files': searchResult([fileFixture()])}
		});
		await waitForText('Select two volumes to compare');
		const choose = async (index: number, value: string) => {
			const select = document.querySelectorAll('select')[index]!;
			await run(() => {
				select.value = value;
				select.dispatchEvent(new Event('change', {bubbles: true}));
			});
		};
		const asked = (filters: SearchFilters) =>
			waitFor(() => JSON.stringify(searches(app).at(-1)?.filters) === JSON.stringify(filters), JSON.stringify(filters));

		await choose(0, 'volume-root');
		await choose(1, 'volume-data');
		await asked({volumes: ['volume-root'], not_on_volumes: ['volume-data']});
		expect(app.text()).toContain('Both volumes are on one physical disk');
		expect(app.text()).toContain('500 files have no content hash and cannot be compared.');

		await click(button('Shared'));
		await asked({volumes: ['volume-root', 'volume-data'], on_volumes: ['volume-root', 'volume-data']});
		await click(button('Unique to Data'));
		await asked({volumes: ['volume-data'], not_on_volumes: ['volume-root']});

		await choose(1, 'volume-usb');
		await asked({volumes: ['volume-usb'], not_on_volumes: ['volume-root']});
		expect(app.text()).not.toContain('Both volumes are on one physical disk');
		expect(app.text()).toContain('The physical disk of USB is unknown');
	});
});

describe('daemon manager', () => {
	test('shows the status the host reports and starts or stops the daemon', async () => {
		let running = false;
		const getDaemonStatus = mock(async () => ({
			is_running: running,
			socket_path: '/run/user/1000/wingdrive.sock',
			server_url: 'http://127.0.0.1:9420',
			started_by_us: running
		}));
		const startDaemonProcess = mock(async () => {
			running = true;
		});
		const stopDaemonProcess = mock(async () => {
			running = false;
		});
		const app = await mountApp({
			url: '/daemon',
			platform: {getDaemonStatus, startDaemonProcess, stopDaemonProcess} as unknown as Partial<Platform>
		});
		await waitForText('/run/user/1000/wingdrive.sock');
		expect(app.text()).toContain('http://127.0.0.1:9420');

		await click(button('Start Daemon'));
		await waitFor(() => startDaemonProcess.mock.calls.length === 1, 'the start request');
		await click(button('Stop Daemon'));
		await waitFor(() => stopDaemonProcess.mock.calls.length === 1, 'the stop request');
		expect(getDaemonStatus.mock.calls.length).toBeGreaterThan(1);
	});
});

describe('collections', () => {
	test('favorites lists what the search returns and reports a failure', async () => {
		await mountApp({
			url: '/favorites',
			answers: {'query:search.files': searchResult([fileFixture({name: 'will', extension: 'pdf', favorite: true})])}
		});
		await waitForText('will.pdf');
		cleanup();

		const failing = await mountApp({url: '/favorites'});
		await waitForText('Could not load favorites');
		expect(failing.text()).not.toContain('will.pdf');
	});

	test('a tag route lists the files that carry the tag', async () => {
		const app = await mountApp({
			url: '/tag/tag-1',
			answers: {'query:files.by_tag': {files: [fileFixture({name: 'invoice', extension: 'pdf'})]}}
		});
		await waitForText('invoice.pdf');
		expect(app.daemon.callsTo('query:files.by_tag')[0]).toMatchObject({tag_id: 'tag-1'});
	});

	test('a location that cannot be opened offers a retry and a way out', async () => {
		const app = await mountApp({url: '/tag/tag-1'});
		await waitForText('Could not open this location');
		await click(button('Go to Overview'));
		await waitFor(() => app.url() === '/', 'the overview');
	});
});

describe('source details', () => {
	const source: SourceInfo = {
		id: 'source-1', name: 'Project Notes', data_type: 'note', adapter_id: 'obsidian',
		item_count: 2, last_synced: null, status: 'ready'
	};
	const item: SourceItem = {
		id: 'item-1', external_id: 'meeting.md', title: 'Meeting notes',
		preview: 'Decisions about the archive', subtitle: 'Work', date: '2026-12-01T10:00:00Z'
	};
	const hit: SourceSearchHit = {
		...item, snippet: 'About the \u0002archive\u0003', source_id: source.id, source_name: source.name,
		adapter_id: source.adapter_id, data_type: source.data_type, flagged: false
	};
	const answers = {
		'query:sources.get': source,
		'query:sources.list_items': [item],
		'query:sources.get_item': item,
		'query:sources.related': {groups: []},
		'query:adapters.store.list': {adapters: []}
	};

	test('opens a linked search hit and closes only its item panel', async () => {
		const search = {hits: [hit]} satisfies SearchSourcesOutput;
		const app = await mountApp({
			url: '/sources/source-1?q=archive&item=item-1',
			answers: {...answers, 'query:sources.search': search}
		});
		try {
			await waitForText('Decisions about the archive');
			expect(app.daemon.callsTo('query:sources.search')).toContainEqual({query: 'archive', source_id: source.id, limit: 200});
			expect(app.daemon.callsTo('query:sources.get_item')).toContainEqual({source_id: source.id, item_id: item.id});
			await click(button('Close item'));
			await waitFor(() => app.url() === '/sources/source-1?q=archive', 'the source search without an open item');
			expect(app.text()).toContain('Meeting notes');
		} finally {
			app.unmount();
		}
	}, 15_000);

	test('keeps loaded matches available when source-wide search fails', async () => {
		const app = await mountApp({
			url: '/sources/source-1?q=archive',
			answers: {...answers, 'query:sources.search': () => {throw new Error('source index unavailable');}}
		});
		try {
			await waitForText('Meeting notes');
			await click(button(/^Meeting notes/));
			await waitFor(() => app.url().includes('item=item-1'), 'the selected item in the tab URL');
		} finally {
			app.unmount();
		}
	}, 15_000);

	test('surfaces a failed sync and retries the same source', async () => {
		const sync = mock(async () => {
			if (sync.mock.calls.length === 1) throw new Error('source temporarily unavailable');
			return {};
		});
		const app = await mountApp({url: '/sources/source-1', answers: {...answers, 'action:sources.sync.input': sync}});
		try {
			await waitForText('Meeting notes');
			await click(button('Sync'));
			await waitForText('source temporarily unavailable');
			await click(button('Retry sync'));
			await waitFor(() => !app.text().includes('source temporarily unavailable'), 'the cleared sync error');
			expect(app.daemon.callsTo('action:sources.sync.input')).toEqual([{source_id: source.id}, {source_id: source.id}]);
		} finally {
			app.unmount();
		}
	}, 15_000);
});
