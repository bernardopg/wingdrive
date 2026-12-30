import {afterEach, expect, test} from 'bun:test';

import {act, cleanup, fakeDaemon, mount, waitFor} from '../../__tests__/harness';
import {useLibraryQuery} from '../../contexts/WingDriveContext';

const {SourceSyncWatcher, isSourceSyncEnd, isSourceSyncProgress} = await import('./SourceSyncWatcher');

afterEach(cleanup);

function SourceList() {
	const {data} = useLibraryQuery({type: 'sources.list', input: {data_type: null}});
	return <p>{data ? `${data.length} sources` : 'loading'}</p>;
}

test('a finished source sync refreshes the source queries', async () => {
	let sources: unknown[] = [];
	const daemon = fakeDaemon({'query:sources.list': () => sources});
	const view = await mount(
		<>
			<SourceSyncWatcher />
			<SourceList />
		</>,
		{daemon}
	);
	await waitFor(() => view.text().includes('0 sources'));
	const fetched = () => daemon.callsTo('query:sources.list').length;
	const before = fetched();

	// Other jobs leave the list alone.
	await act(async () => {
		daemon.emit({JobCompleted: {job_id: 'a', job_type: 'indexer', device_id: 'd', output: {type: 'Empty'}}});
		daemon.emit({JobProgress: {job_id: 'b', job_type: 'indexer'}});
		daemon.emit({JobStarted: {job_id: 'b', job_type: 'source_sync'}});
	});
	expect(fetched()).toBe(before);

	sources = [{id: 'notes'}];
	await act(async () => {
		daemon.emit({JobCompleted: {job_id: 'c', job_type: 'source_sync', device_id: 'd', output: {type: 'Empty'}}});
	});
	await waitFor(() => view.text().includes('1 sources'));
	expect(fetched()).toBe(before + 1);
});

function SourceItems() {
	const {data} = useLibraryQuery({type: 'sources.list_items', input: {source_id: 's', limit: 1, offset: 0}});
	return <p>{data ? 'items' : 'no items'}</p>;
}

test('a running sync refreshes how far it is, but not the items', async () => {
	let count = 0;
	const daemon = fakeDaemon({
		'query:sources.list': () => Array.from({length: count}),
		'query:sources.list_items': []
	});
	const view = await mount(
		<>
			<SourceSyncWatcher />
			<SourceList />
			<SourceItems />
		</>,
		{daemon}
	);
	await waitFor(() => view.text().includes('0 sources') && view.text().endsWith('items'));
	const items = daemon.callsTo('query:sources.list_items').length;
	count = 3;
	await act(async () => {
		daemon.emit({JobProgress: {job_id: 'b', job_type: 'source_sync'}});
	});
	await waitFor(() => view.text().includes('3 sources'));
	expect(daemon.callsTo('query:sources.list_items')).toHaveLength(items);
	expect(isSourceSyncProgress({JobCompleted: {job_type: 'source_sync'}})).toBe(false);
	expect(isSourceSyncProgress(null)).toBe(false);
});

test('failed and cancelled syncs count as ended', () => {
	expect(isSourceSyncEnd({JobFailed: {job_type: 'source_sync', error: 'x'}})).toBe(true);
	expect(isSourceSyncEnd({JobCancelled: {job_type: 'source_sync'}})).toBe(true);
	expect(isSourceSyncEnd({JobCompleted: {job_type: 'file_copy'}})).toBe(false);
	expect(isSourceSyncEnd({JobStarted: {job_type: 'source_sync'}})).toBe(false);
	expect(isSourceSyncEnd(null)).toBe(false);
	expect(isSourceSyncEnd('JobCompleted')).toBe(false);
});
