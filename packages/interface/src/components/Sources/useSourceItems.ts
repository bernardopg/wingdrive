import type { SourceItem } from "@wingdrive/ts-client";
import { useCallback, useEffect, useRef, useState } from "react";
import { useLibraryQuery } from "../../contexts/WingDriveContext";

/** Items the list of a source loads at a time. */
export const SOURCE_PAGE_SIZE = 100;

/**
 * The list `shown` after its first page was read again as `page`. What was loaded below the page
 * stays when the two meet. When more than a page arrived, nobody knows what lies between them, so
 * the list starts over with the page.
 */
export function withFirstPage(shown: SourceItem[], page: SourceItem[]): SourceItem[] {
	const last = page[page.length - 1];
	if (!last || page.length < SOURCE_PAGE_SIZE) return page;
	const meet = shown.some((item) => item.position >= last.position);
	return meet ? [...page, ...shown.filter((item) => item.position < last.position)] : page;
}

/** Whether `page` holds an item that arrived after everything in `shown`. */
export function hasNewer(shown: SourceItem[], page: SourceItem[]): boolean {
	const [newest] = shown;
	return newest !== undefined && page.some((item) => item.position > newest.position);
}

/**
 * The items of a source, newest first, loaded page by page while a person scrolls.
 *
 * Each page starts below the last item of the list, so items that arrive or go meanwhile neither
 * repeat nor hide another. New items stand above all others. Someone who `isReading` further down
 * keeps their place: the new items wait in `hasNew` until `showNew` is called.
 */
export function useSourceItems(sourceId: string, isReading: () => boolean) {
	const [items, setItems] = useState<SourceItem[]>([]);
	const [hasMore, setHasMore] = useState(true);
	const [loadingMore, setLoadingMore] = useState(false);
	const [waiting, setWaiting] = useState<SourceItem[] | null>(null);
	// The latest of each, for effects that must run only when a page arrives.
	const latest = useRef({ items, isReading });
	latest.current = { items, isReading };

	const first = useLibraryQuery({
		type: "sources.list_items",
		input: { source_id: sourceId, limit: SOURCE_PAGE_SIZE, offset: 0, after: null },
	});

	const show = useCallback((page: SourceItem[]) => {
		const next = withFirstPage(latest.current.items, page);
		setItems(next);
		setWaiting(null);
		// Below a list that kept its older items, what is left is as before.
		if (next.length === page.length) setHasMore(page.length >= SOURCE_PAGE_SIZE);
	}, []);

	const page = first.data;
	useEffect(() => {
		if (!page) return;
		const { items: shown, isReading: reading } = latest.current;
		if (reading() && hasNewer(shown, page)) setWaiting(page);
		else show(page);
	}, [page, show]);

	const after = items[items.length - 1]?.position ?? null;
	const next = useLibraryQuery(
		{
			type: "sources.list_items",
			input: { source_id: sourceId, limit: SOURCE_PAGE_SIZE, offset: 0, after },
		},
		{ enabled: loadingMore && after !== null },
	);
	const nextPage = next.data;
	useEffect(() => {
		if (!nextPage || !loadingMore) return;
		setItems((shown) => [...shown, ...nextPage]);
		setHasMore(nextPage.length >= SOURCE_PAGE_SIZE);
		setLoadingMore(false);
	}, [nextPage, loadingMore]);

	const failed = first.error && items.length === 0 ? first : loadingMore && next.error ? next : null;
	return {
		items,
		isLoading: first.isLoading,
		/** Why the first or the next page did not load. */
		error: failed?.error ?? null,
		retry: () => void failed?.refetch(),
		isLoadingMore: loadingMore && !next.error,
		loadMore: useCallback(() => setLoadingMore(true), []),
		hasMore: hasMore && !loadingMore,
		hasNew: waiting !== null,
		showNew: () => {
			if (waiting) show(waiting);
		},
	};
}
