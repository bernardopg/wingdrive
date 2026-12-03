import {afterEach, describe, expect, mock, test} from 'bun:test';
import type {SearchSourcesOutput, SourceInfo, SourceItem, SourceSearchHit} from '@wingdrive/ts-client';
import {allByRole, button, byText, cleanup, click, fileFixture, waitFor, waitForText} from './__tests__/harness';
import {mountApp} from './__tests__/appHarness';
import {deviceFixture, locationFixture} from './__tests__/fixtures';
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
	test('shows what is at risk per volume and links to the at-risk files', async () => {
		const app = await mountApp({
			url: '/redundancy',
			answers: {
				'query:redundancy.summary': {
					volumes: [
						{
							volume_uuid: 'volume-root',
							display_name: 'System',
							total_bytes: 100 * 1024 ** 3,
							at_risk_bytes: 40 * 1024 ** 3,
							at_risk_file_count: 4000,
							redundant_bytes: 60 * 1024 ** 3,
							redundant_file_count: 6000,
							total_file_count: 10000
						}
					],
					library_totals: {
						total_unique_content_bytes: 100 * 1024 ** 3,
						total_at_risk_bytes: 40 * 1024 ** 3,
						total_redundant_bytes: 60 * 1024 ** 3,
						replication_score: 0.6
					}
				}
			}
		});
		await waitForText('System');
		expect(app.text()).toContain('40');
		expect(app.text()).toContain('60');
		expect(app.text()).not.toContain('Loading redundancy data');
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
