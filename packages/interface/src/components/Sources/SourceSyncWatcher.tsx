import {useQueryClient} from '@tanstack/react-query';

import {useEvent} from '../../hooks/useEvent';

/** The job a source sync runs as (`SourceSyncJob::NAME`). */
const SOURCE_SYNC_JOB = 'source_sync';

const JOB_ENDS = ['JobCompleted', 'JobFailed', 'JobCancelled'] as const;

/** Whether `event` reports that a source sync finished, failed or was cancelled. */
export function isSourceSyncEnd(event: unknown): boolean {
	if (!event || typeof event !== 'object') return false;
	return JOB_ENDS.some((kind) => {
		const data = (event as Record<string, {job_type?: unknown} | undefined>)[kind];
		return data?.job_type === SOURCE_SYNC_JOB;
	});
}

/** Whether `event` says how far a running source sync is. The daemon sends one a second. */
export function isSourceSyncProgress(event: unknown): boolean {
	if (!event || typeof event !== 'object') return false;
	const {JobProgress: data} = event as {JobProgress?: {job_type?: unknown}};
	return data?.job_type === SOURCE_SYNC_JOB;
}

/** The queries that say how far a source is, without its items. */
const PROGRESS_QUERIES: readonly unknown[] = ['sources.list', 'sources.get'];

/**
 * Refreshes every source query when a source sync ends, so the list leaves "syncing" and shows
 * the new item count and the source's items without a reload. Before, the Sources page kept
 * showing "syncing" and the old count until it was opened again. While a sync runs, only what
 * says how far it is refreshes. Mounted once, in the main window.
 */
export function SourceSyncWatcher() {
	const queryClient = useQueryClient();

	useEvent([...JOB_ENDS, 'JobProgress'], (event) => {
		if (isSourceSyncProgress(event)) {
			void queryClient.invalidateQueries({
				predicate: (query) => PROGRESS_QUERIES.includes(query.queryKey[0])
			});
		}
		if (!isSourceSyncEnd(event)) return;
		void queryClient.invalidateQueries({
			predicate: (query) =>
				typeof query.queryKey[0] === 'string' && query.queryKey[0].startsWith('sources.')
		});
	});

	return null;
}
