/**
 * # Order of live listings
 *
 * A change event does not say where a new row belongs. The daemon sorts with data that the event leaves
 * out, such as the date a photo was taken. So a new row shows at once, at the end, and the listing is
 * fetched again to put it in its place.
 */

import type { QueryClient, QueryKey } from "@tanstack/react-query";

/** Wait before a fetch. It gathers the events of one copy or one save. */
const SHORTEST_MS = 250;
/**
 * Rows that keep coming, as during indexing, double the time between two fetches up to this. A listing
 * without new rows for as long starts over, so a person who adds files one by one does not wait.
 */
const LONGEST_MS = 5_000;

interface Refresh {
	timer?: ReturnType<typeof setTimeout>;
	/** Time to leave between the end of the last fetch and the next one. */
	pause: number;
	/** End of that fetch. Missing until it ends. */
	fetchedAt?: number;
}

const refreshes = new WeakMap<object, Refresh>();

const findQuery = (queryClient: QueryClient, queryKey: QueryKey) =>
	queryClient.getQueryCache().find({ queryKey, exact: true });

/** Fetches a listing again after new rows, and less often the longer they keep coming. */
export function scheduleOrderRefetch(queryClient: QueryClient, queryKey: QueryKey) {
	const query = findQuery(queryClient, queryKey);
	// After a fetch that is running, `repeatAfterFetch` adds the row again if the answer lacks it.
	if (!query || query.state.fetchStatus === "fetching") return;
	const last = refreshes.get(query);
	// The fetch to come is newer than this row.
	if (last?.timer) return;
	const elapsed = last?.fetchedAt === undefined ? 0 : Date.now() - last.fetchedAt;
	const pause = last && elapsed < LONGEST_MS ? Math.min(last.pause * 2, LONGEST_MS) : SHORTEST_MS;
	const refresh: Refresh = { pause };
	refresh.timer = setTimeout(() => {
		refresh.timer = undefined;
		// A view that closed meanwhile fetches when it opens again.
		void queryClient.invalidateQueries({ queryKey, exact: true }, { cancelRefetch: false }).finally(() => {
			refresh.fetchedAt = Date.now();
		});
	}, Math.max(SHORTEST_MS, pause - elapsed));
	refreshes.set(query, refresh);
}

/**
 * Applies a change again after the fetch that is running, if there is one.
 *
 * The answer can be older than the change and replaces the whole listing. A new file would vanish and a
 * deleted one would return.
 */
export function repeatAfterFetch(queryClient: QueryClient, queryKey: QueryKey, change: () => void) {
	const query = findQuery(queryClient, queryKey);
	if (query?.state.fetchStatus !== "fetching") return;
	// The query stores its answer first, because it waits for the same promise since the fetch started.
	// A fetch that was cancelled or failed replaced nothing.
	void query.promise?.then(change, () => {});
}

/** The IDs of the rows of a listing: an array, or an object that holds one. */
export function rowIds(data: unknown): Set<unknown> | null {
	const rows = Array.isArray(data)
		? data
		: data && typeof data === "object"
			? Object.values(data).find(Array.isArray)
			: undefined;
	return rows ? new Set(rows.map((row: { id?: unknown } | null) => row?.id)) : null;
}
