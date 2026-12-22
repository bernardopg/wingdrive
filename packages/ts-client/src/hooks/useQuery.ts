// @ts-nocheck
import { useCallback, useSyncExternalStore } from "react";
import { useQueries, useQuery, type UseQueryOptions, type UseQueryResult } from "@tanstack/react-query";
import { useWingDriveClient } from "./useClient";
import type { CoreQuery, LibraryQuery } from "../generated/types";
import { WIRE_METHODS } from "../generated/types";

// Selection can happen after the initial render, including a silent restore from another window.
function useSelectedLibrary(client: ReturnType<typeof useWingDriveClient>) {
	const subscribe = useCallback((notify: () => void) => {
		client.on("library-selection", notify);
		return () => client.off("library-selection", notify);
	}, [client]);
	const snapshot = () => client.getCurrentLibraryId();
	return useSyncExternalStore(subscribe, snapshot, snapshot);
}

/**
 * Type-safe hook for core-scoped queries
 *
 * @example
 * ```tsx
 * function LibraryList() {
 *   const { data: libraries } = useCoreQuery({
 *     type: 'libraries.list',
 *     input: {}
 *   });
 *
 *   return <div>{libraries?.map(lib => lib.name)}</div>;
 * }
 * ```
 */
export function useCoreQuery<T extends CoreQuery["type"]>(
	query: { type: T; input: Extract<CoreQuery, { type: T }>["input"] },
	options?: Omit<
		UseQueryOptions<Extract<CoreQuery, { type: T }>["output"]>,
		"queryKey" | "queryFn"
	>
): UseQueryResult<Extract<CoreQuery, { type: T }>["output"]> {
	const client = useWingDriveClient();
	const wireMethod = WIRE_METHODS.coreQueries[query.type];  // ← Auto-generated!

	return useQuery({
		queryKey: [query.type, query.input],
		queryFn: () => client.execute(wireMethod, query.input),
		...options,
	}) as UseQueryResult<Extract<CoreQuery, { type: T }>["output"]>;
}

/**
 * Type-safe hook for library-scoped queries
 *
 * Automatically uses the current library ID from the client
 *
 * @example
 * ```tsx
 * function FileExplorer() {
 *   const { data: files } = useLibraryQuery({
 *     type: 'files.directory_listing',
 *     input: { path: '/' }
 *   });
 *
 *   const { data: jobs } = useLibraryQuery({
 *     type: 'jobs.list',
 *     input: {}
 *   });
 *
 *   return <div>{files?.entries.map(file => file.name)}</div>;
 * }
 * ```
 */
export function useLibraryQuery<T extends LibraryQuery["type"]>(
	query: { type: T; input: Extract<LibraryQuery, { type: T }>["input"] },
	options?: Omit<
		UseQueryOptions<Extract<LibraryQuery, { type: T }>["output"]>,
		"queryKey" | "queryFn"
	>
): UseQueryResult<Extract<LibraryQuery, { type: T }>["output"]> {
	const client = useWingDriveClient();
	const wireMethod = WIRE_METHODS.libraryQueries[query.type];  // ← Auto-generated!
	const libraryId = useSelectedLibrary(client);

	return useQuery({
		queryKey: [query.type, libraryId, query.input],
		queryFn: () => {
			if (!libraryId) {
				throw new Error("No library selected. Use client.switchToLibrary() first.");
			}

			// Client.execute() automatically adds library_id to the request
			// as a sibling field (not inside payload)
			return client.execute(wireMethod, query.input, libraryId);
		},
		...options,
		// After the spread, so `enabled: true` cannot run the query without a library.
		enabled: !!libraryId && (options?.enabled ?? true),
	}) as UseQueryResult<Extract<LibraryQuery, { type: T }>["output"]>;
}

/**
 * Runs the same library query for each input, such as one directory listing
 * per expanded folder. Results share the cache of `useLibraryQuery` and come
 * back in input order.
 *
 * @example
 * ```tsx
 * const listings = useLibraryQueries("files.directory_listing", expandedInputs);
 * ```
 */
export function useLibraryQueries<T extends LibraryQuery["type"]>(
	type: T,
	inputs: Extract<LibraryQuery, { type: T }>["input"][],
	options?: Omit<
		UseQueryOptions<Extract<LibraryQuery, { type: T }>["output"]>,
		"queryKey" | "queryFn"
	>
): UseQueryResult<Extract<LibraryQuery, { type: T }>["output"]>[] {
	const client = useWingDriveClient();
	const wireMethod = WIRE_METHODS.libraryQueries[type];
	const libraryId = useSelectedLibrary(client);

	return useQueries({
		queries: inputs.map((input) => ({
			queryKey: [type, libraryId, input],
			queryFn: () => {
				if (!libraryId) {
					throw new Error("No library selected. Use client.switchToLibrary() first.");
				}
				return client.execute(wireMethod, input, libraryId);
			},
			...options,
			enabled: !!libraryId && (options?.enabled ?? true),
		})),
	}) as UseQueryResult<Extract<LibraryQuery, { type: T }>["output"]>[];
}
