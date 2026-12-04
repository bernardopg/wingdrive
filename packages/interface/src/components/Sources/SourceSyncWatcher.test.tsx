import {afterEach, expect, test} from 'bun:test';

import {act, cleanup, fakeDaemon, mount, waitFor} from '../../__tests__/harness';
import {useLibraryQuery} from '../../contexts/WingDriveContext';

const {SourceSyncWatcher, isSourceSyncEnd} = await import('./SourceSyncWatcher');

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

	// Other jobs and other events leave the list alone.
	await act(async () => {
		daemon.emit({JobCompleted: {job_id: 'a', job_type: 'indexer', device_id: 'd', output: {type: 'Empty'}}});
		daemon.emit({JobProgress: {job_id: 'b', job_type: 'source_sync'}});
	});
	expect(fetched()).toBe(before);

	sources = [{id: 'notes'}];
	await act(async () => {
		daemon.emit({JobCompleted: {job_id: 'c', job_type: 'source_sync', device_id: 'd', output: {type: 'Empty'}}});
	});
	await waitFor(() => view.text().includes('1 sources'));
	expect(fetched()).toBe(before + 1);
});

test('failed and cancelled syncs count as ended', () => {
	expect(isSourceSyncEnd({JobFailed: {job_type: 'source_sync', error: 'x'}})).toBe(true);
	expect(isSourceSyncEnd({JobCancelled: {job_type: 'source_sync'}})).toBe(true);
	expect(isSourceSyncEnd({JobCompleted: {job_type: 'file_copy'}})).toBe(false);
	expect(isSourceSyncEnd({JobStarted: {job_type: 'source_sync'}})).toBe(false);
	expect(isSourceSyncEnd(null)).toBe(false);
	expect(isSourceSyncEnd('JobCompleted')).toBe(false);
});
