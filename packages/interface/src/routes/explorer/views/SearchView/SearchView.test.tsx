import type { SearchedSource, SearchSourcesOutput, SourceSearchHit } from '@wingdrive/ts-client';
import { afterEach, beforeEach, expect, test } from 'bun:test';
import { mountExplorer } from '../../../../__tests__/explorerHarness';
import { deviceFixture, locationFixture } from '../../../../__tests__/fixtures';
import { act, button, cleanup, click, fakeDaemon, fakeLayout, settle, waitFor, waitForText } from '../../../../__tests__/harness';

const {ExplorerView} = await import('../../ExplorerView');
const {SourceSyncWatcher} = await import('../../../../components/Sources/SourceSyncWatcher');

let restoreLayout = () => {};
beforeEach(() => {
	restoreLayout = fakeLayout();
});
afterEach(() => {
	cleanup();
	restoreLayout();
});

const HOUR = 60 * 60 * 1000;
const hoursAgo = (hours: number) => new Date(Date.now() - hours * HOUR - 1000).toISOString();

function hit(id: string, source_id: string, title: string): SourceSearchHit {
	return {
		id, external_id: id, title, subtitle: null, preview: null, snippet: null, date: null,
		source_id, source_name: source_id, adapter_id: 'obsidian', data_type: 'note', flagged: false
	};
}

function searched(name: string, match_count: number, source: Partial<SearchedSource['source']> = {}, pending_count = 0): SearchedSource {
	return {
		source: {
			id: name, name, data_type: 'note', adapter_id: 'obsidian', item_count: 1,
			last_synced: hoursAgo(2), status: 'idle', stale: false, ...source
		},
		match_count, pending_count, failed: false
	};
}

/** The explorer on a folder where no file matches, with `found` as the answer of the sources. */
async function search(scope: 'folder' | 'library', found: SearchSourcesOutput, language = 'en') {
	const daemon = fakeDaemon({
		'query:jobs.list': {jobs: []},
		'query:devices.list': [deviceFixture()],
		'query:locations.list': {locations: [locationFixture()]},
		'query:volumes.list': {volumes: []},
		'query:wings.list': {wings: []},
		'query:files.templates': {templates: []},
		'query:files.vcs_status': {entries: []},
		'query:files.directory_listing': {files: [], total_count: 0, has_more: false},
		'action:search.start.input': {query_id: 'q', job_id: 'j'},
		'query:search.results': {phase: 'Complete', revision: 1, output: {files: [], total_found: 0, facets: {}}},
		'query:sources.search': found
	});
	const view = await mountExplorer(<><SourceSyncWatcher /><ExplorerView /></>, {daemon, language});
	await settle(4);
	await view.run(({explorer}) => explorer.enterSearchMode('harn', scope));
	await waitFor(() => daemon.callsTo('query:sources.search').length > 0, 'the source search');
	await settle(2);
	return {view, daemon};
}

test('a folder search tells how many source items match and opens them in the library', async () => {
	const {view} = await search('folder', {
		hits: [hit('1', 'Vault', 'Test harness')],
		sources: [searched('Vault', 12)]
	});
	await waitForText('12 matches in your sources');
	expect(view.text()).not.toContain('Test harness');

	await click(button('12 matches in your sources. Search the library to see them'));
	expect(view.handles().explorer.mode).toMatchObject({type: 'search', scope: 'library', query: 'harn'});
	await waitForText('Test harness');
	expect(view.text()).not.toContain('Search the library to see');
}, 15_000);

test('a folder search without source matches shows no link', async () => {
	const {view} = await search('folder', {hits: [], sources: [searched('Vault', 0)]});
	await waitForText('No results');
	expect(view.text()).not.toContain('in your sources');
}, 15_000);

test('an item a sync adds shows in the search already on screen', async () => {
	const {view, daemon} = await search('library', {
		hits: [hit('1', 'Vault', 'Test harness')],
		sources: [searched('Vault', 1)]
	});
	await waitForText('Test harness');
	expect(view.text()).not.toContain('Harness review');

	daemon.answer('query:sources.search', {
		hits: [hit('1', 'Vault', 'Test harness'), hit('2', 'Vault', 'Harness review')],
		sources: [searched('Vault', 2, {last_synced: new Date().toISOString()})]
	});
	await act(async () => {
		daemon.emit({JobCompleted: {job_id: 's', job_type: 'source_sync', device_id: 'd', output: {type: 'Empty'}}});
	});
	await waitForText('Harness review');
	expect(view.text()).toContain('2 matches in your sources');
	expect(view.text()).toContain('Updated just now');
}, 15_000);

test('each source shows how current it is and a stale one is named without a match', async () => {
	const {view} = await search('library', {
		hits: [hit('1', 'Home', 'Harness plan'), hit('2', 'Work', 'Harness plan')],
		sources: [
			searched('Home', 1),
			searched('Mail', 0, {status: 'error', stale: true}),
			searched('Work', 1, {status: 'error', stale: true, last_synced: hoursAgo(48)}, 3)
		]
	});
	await waitForText('Harness plan');
	const text = view.text();
	expect(text).toContain('Updated 2h ago');
	expect(text).toContain('Last sync failed. Last good sync: 2d ago · 3 items are not searchable yet');
	expect(text).toContain('Newer items may be missing from Mail');
}, 15_000);

test('a stale source is named when nothing matches, in Portuguese too', async () => {
	const {view} = await search('library', {
		hits: [],
		sources: [searched('Correio', 0, {status: 'error', stale: true})]
	}, 'pt');
	await waitForText('Itens mais novos podem faltar em Correio');
	expect(view.text()).not.toContain('nas suas fontes');
}, 15_000);
