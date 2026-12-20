import type {WingDriveClient} from './client';
import {
	WIRE_METHODS,
	type FileSearchInput,
	type FileSearchOutput,
	type SearchCancelInput,
	type SearchCancelOutput,
	type SearchReceipt,
	type SearchResultsInput,
	type SearchSnapshot,
	type SearchStartInput
} from './generated/types';

/** Keep every request on the library that issued the receipt, even across a tab switch. */
export async function backgroundSearch(
	client: WingDriveClient,
	libraryId: string,
	search: FileSearchInput,
	signal: AbortSignal,
	preview: (page: FileSearchOutput) => void
): Promise<FileSearchOutput> {
	signal.throwIfAborted();
	const start = WIRE_METHODS.libraryActions['search.start'];
	let receipt: SearchReceipt;
	try {
		receipt = await client.execute<SearchStartInput, SearchReceipt>(
			start,
			{search},
			libraryId
		);
	} catch (error) {
		// Desktop and daemon versions may differ during an update.
		if (
			error instanceof Error &&
			error.message.includes('Unknown method: ' + start)
		) {
			signal.throwIfAborted();
			const page = await client.execute<FileSearchInput, FileSearchOutput>(
				WIRE_METHODS.libraryQueries['search.files'],
				search,
				libraryId
			);
			signal.throwIfAborted();
			return page;
		}
		throw error;
	}
	const {query_id} = receipt;
	const cancel = () => {
		void client
			.execute<SearchCancelInput, SearchCancelOutput>(
				WIRE_METHODS.libraryActions['search.cancel'],
				{query_id},
				libraryId
			)
			.catch(() => {});
	};
	if (signal.aborted) cancel();
	signal.throwIfAborted();
	signal.addEventListener('abort', cancel, {once: true});
	try {
		let after: number | null = null;
		for (;;) {
			const state: SearchSnapshot = await client.execute<
				SearchResultsInput,
				SearchSnapshot
			>(
				WIRE_METHODS.libraryQueries['search.results'],
				{query_id, after},
				libraryId
			);
			signal.throwIfAborted();
			if (state.phase === 'Complete' && state.output) return state.output;
			if (
				state.phase === 'Failed' ||
				state.phase === 'Cancelled' ||
				state.phase === 'Complete'
			) {
				throw new Error(state.error ?? state.phase);
			}
			if (
				state.phase === 'Preview' &&
				state.output &&
				state.revision !== after
			) {
				preview(state.output);
			}
			after = state.revision;
		}
	} finally {
		signal.removeEventListener('abort', cancel);
	}
}
