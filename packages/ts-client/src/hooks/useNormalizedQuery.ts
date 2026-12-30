/**
 * useNormalizedQuery - Normalized cache with real-time updates
 *
 * A typesafe TanStack Query wrapper providing instant cache updates
 * via filtered WebSocket subscriptions. The counterpart to the Identifiable
 * trait in the Rust core, processing ResourceEvents to update the cache.
 * - Runtime type safety with Valibot
 * - Deep merging with ts-deepmerge
 * - Stable callbacks with React 19 useEvent
 * - Rrror handling with tiny-invariant
 *
 * ## Example
 *
 * ```tsx
 * const { data: files } = useNormalizedQuery({
 *   query: "files.directory_listing",
 *   input: { path: currentPath },
 *   resourceType: 'file',
 *   pathScope: currentPath,
 *   includeDescendants: false, // Exact mode - only direct children
 * });
 * ```
 */

import { hashKey, QueryClient, useQuery, useQueryClient } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState } from "react";
import invariant from "tiny-invariant";
import type { Simplify } from "type-fest";
import * as v from "valibot";
import type { WingDriveClient } from "../client";
import type { Device, Event, WingPath } from "../generated/types";
import { repeatAfterFetch, rowIds, scheduleOrderRefetch } from "./listingOrder";
import { useWingDriveClient } from "./useClient";

// Types

export type UseNormalizedQueryOptions<I, O = any, TSelected = O> = Simplify<{
	/** Query method to call (e.g., "files.directory_listing") */
	query: string;
	/** Publish intermediate snapshots under the same cache key. */
	fetchPage?: (
		client: WingDriveClient,
		libraryId: string,
		input: I,
		signal: AbortSignal,
		preview: (page: O) => void,
	) => Promise<O>;
	/** Input for the query */
	input: I;
	/** Resource type for event filtering (e.g., "file", "location") */
	resourceType: string;
	/** Whether query is enabled (default: true) */
	enabled?: boolean;
	/**
	 * Keep the result fresh through resource events (default: true). Each
	 * subscription holds its own daemon connection, so views that run many
	 * small queries at once turn this off and rely on refetching instead.
	 */
	live?: boolean;
	/** Optional path scope for server-side filtering */
	pathScope?: WingPath;
	/** Whether to include descendants (recursive) or only direct children (exact) */
	includeDescendants?: boolean;
	/** Resource ID for single-resource queries */
	resourceId?: string;
	/**
	 * Whether a changed resource belongs in the result, for a query that lists
	 * one kind of resource. The daemon filters events by type and path only.
	 */
	resourceFilter?: (resource: any) => boolean;
	/** Refetch instead of merging events, for global or filtered collections. */
	refetchOnResourceChange?: boolean;
	/** Enable debug logging for this query instance */
	debug?: boolean;
	/** Optional select function to transform query data */
	select?: (data: O) => TSelected;
	/**
	 * Poll interval; only active while the callback returns a number. Use to
	 * bridge gaps where no event exists yet (e.g. first-visit ephemeral
	 * indexing returning an empty listing while the indexer warms up).
	 */
	refetchInterval?:
		| number
		| false
		| ((query: {
				state: { data: O | undefined; dataUpdateCount: number };
		  }) => number | false | undefined);
}>;

// Runtime Validation Schemas (Valibot)

const ResourceChangedSchema = v.object({
	ResourceChanged: v.object({
		resource_type: v.string(),
		resource: v.any(),
		metadata: v.nullish(
			v.object({
				no_merge_fields: v.optional(v.array(v.string())),
				affected_paths: v.optional(v.array(v.any())),
				alternate_ids: v.optional(v.array(v.any())),
			}),
		),
	}),
});

const ResourceChangedBatchSchema = v.object({
	ResourceChangedBatch: v.object({
		resource_type: v.string(),
		resources: v.array(v.any()),
		metadata: v.nullish(
			v.object({
				no_merge_fields: v.optional(v.array(v.string())),
				affected_paths: v.optional(v.array(v.any())),
				alternate_ids: v.optional(v.array(v.any())),
			}),
		),
	}),
});

const ResourceDeletedSchema = v.object({
	ResourceDeleted: v.object({
		resource_type: v.string(),
		resource_id: v.string(),
	}),
});

// Main Hook

/**
 * useNormalizedQuery - Main hook
 */
export function useNormalizedQuery<I, O = any, TSelected = O>(
	options: UseNormalizedQueryOptions<I, O, TSelected>,
) {
	const client = useWingDriveClient();
	const queryClient = useQueryClient();
	const [libraryId, setLibraryId] = useState<string | null>(
		client.getCurrentLibraryId(),
	);

	// Listen for library changes
	useEffect(() => {
		const handleLibraryChange = (newLibraryId: string) => {
			setLibraryId(newLibraryId);
		};

		client.on("library-changed", handleLibraryChange);
		return () => {
			client.off("library-changed", handleLibraryChange);
		};
	}, [client]);

	const wireMethod = useMemo(
		() => toWireMethod(options.query),
		[options.query],
	);

	// Query key
	const queryKey = useMemo(
		() => [wireMethod, libraryId, options.input],
		[wireMethod, libraryId, JSON.stringify(options.input)],
	);

	// Standard TanStack Query
	const query = useQuery<O, Error, TSelected>({
		queryKey,
		queryFn: async (ctx) => {
			invariant(libraryId, "Library ID must be set before querying");
			if (options.fetchPage) {
				return options.fetchPage(client, libraryId, options.input, ctx.signal, (page) => {
					if (!ctx.signal.aborted) queryClient.setQueryData(queryKey, page);
				});
			}
			return await client.execute<I, O>(wireMethod, options.input);
		},
		enabled: (options.enabled ?? true) && !!libraryId,
		select: options.select,
		// Consumers use this to poll while a background job (e.g. ephemeral
		// indexing of a folder visited for the first time) is still producing
		// results, since no event covers that window yet.
		refetchInterval: options.refetchInterval ?? false,
	});

	// Refs for stable access to latest values without triggering re-subscription
	const optionsRef = useRef(options);
	const queryKeyRef = useRef(queryKey);

	// Update refs on every render
	useEffect(() => {
		optionsRef.current = options;
		queryKeyRef.current = queryKey;
	});

	// Serialize pathScope for deep comparison in dependency array
	// This ensures subscription re-runs when path changes, even if object reference stays same
	const pathScopeSerialized = useMemo(
		() => JSON.stringify(options.pathScope),
		[options.pathScope],
	);

	// Event subscription
	// Only re-subscribe when filter criteria change
	// Using refs for event handler to avoid re-subscription on every render
	const enabled = (options.enabled ?? true) && (options.live ?? true);
	useEffect(() => {
		// A disabled query has nothing to keep fresh. Each subscription holds a
		// daemon connection, and a folder tree whose collapsed rows subscribed
		// anyway used up the daemon's connection limit.
		if (!libraryId || !enabled) return;

		// Skip subscription for file queries without pathScope (prevent overly broad subscriptions)
		// File resources are too numerous - global subscriptions cause massive event spam
		// Single-file queries (FileInspector) will use stale-while-revalidate instead
		if (
			options.resourceType === "file" &&
			!options.pathScope &&
			!options.refetchOnResourceChange
		) {
			return;
		}

		let unsubscribe: (() => void) | undefined;
		let isCancelled = false;

		// Capture current pathScope in closure to prevent stale events from updating wrong query
		const capturedPathScope = options.pathScope;

		const handleEvent = (event: Event) => {
			if (isCancelled) return;
			const isDebug = optionsRef.current.debug;
			if (isDebug) {
				console.log(
					`[useNormalizedQuery] RAW EVENT received:`,
					typeof event,
					event,
				);
			}

			// Guard: only process events if pathScope hasn't changed since subscription
			if (
				JSON.stringify(optionsRef.current.pathScope) !==
				JSON.stringify(capturedPathScope)
			) {
				if (isDebug) {
					console.log(
						`[useNormalizedQuery] STALE pathScope, skipping event`,
					);
				}
				return;
			}

			handleResourceEvent(
				event,
				optionsRef.current,
				queryKeyRef.current,
				queryClient,
				optionsRef.current.debug, // Pass debug flag
			);
		};

		if (options.debug) {
			console.log(
				`[useNormalizedQuery] SUBSCRIBING: resourceType=${options.resourceType}, pathScope=`,
				JSON.stringify(options.pathScope),
				`includeDescendants=${options.includeDescendants ?? false}`,
			);
		}

		client
			.subscribeFiltered(
				{
					resource_type: options.resourceType,
					path_scope: options.pathScope,
					library_id: libraryId,
					include_descendants: options.includeDescendants ?? false,
				},
				handleEvent,
			)
			.then((unsub) => {
				if (isCancelled) {
					if (options.debug) {
						console.log(
							`[useNormalizedQuery] Subscription created but already cancelled`,
						);
					}
					unsub();
				} else {
					if (options.debug) {
						console.log(`[useNormalizedQuery] Subscription ACTIVE`);
					}
					unsubscribe = unsub;
				}
			})
			.catch((error) => {
				if (!isCancelled && options.debug) {
					console.error(
						"[useNormalizedQuery] Subscription failed",
						error,
					);
				}
			});

		return () => {
			if (options.debug) {
				console.log(`[useNormalizedQuery] UNSUBSCRIBING`);
			}
			isCancelled = true;
			unsubscribe?.();
		};
	}, [
		client,
		queryClient,
		options.resourceType,
		options.resourceId,
		options.refetchOnResourceChange,
		pathScopeSerialized, // Use serialized version for deep comparison
		options.includeDescendants,
		libraryId,
		enabled,
		// options and queryKey accessed via refs - don't need to be in deps
	]);

	return query;
}

// Event Handling

/** Delay that gathers a burst of change events into one refetch. */
const REFETCH_COALESCE_MS = 80;

const pendingRefetches = new WeakMap<
	QueryClient,
	Map<string, ReturnType<typeof setTimeout>>
>();

/**
 * Marks the query stale at once and refetches it once the burst of change
 * events is over, never cancelling a fetch in flight.
 *
 * Invalidating per event aborted the running fetch and started a new one:
 * copying a thousand files into a folder, or indexing a large one, requested
 * the whole listing again for every event and could leave it never finishing.
 */
export function scheduleCoalescedRefetch(
	queryClient: QueryClient,
	queryKey: readonly unknown[],
	delay = REFETCH_COALESCE_MS,
) {
	void queryClient.invalidateQueries({
		queryKey,
		exact: true,
		refetchType: "none",
	});

	let timers = pendingRefetches.get(queryClient);
	if (!timers) {
		timers = new Map();
		pendingRefetches.set(queryClient, timers);
	}
	const key = hashKey(queryKey);
	if (timers.has(key)) return;

	const current = () => queryClient.getQueryCache().find({ queryKey, exact: true });
	const query = current();
	const run = () => {
		// Dropped and built again since the event, so it has read everything, unless another event came.
		if (current() !== query && !current()?.state.isInvalidated) {
			timers.delete(key);
			return;
		}
		// A fetch that started before the last event may have missed it: wait for
		// it to finish, then fetch once more.
		if (queryClient.getQueryState(queryKey)?.fetchStatus === "fetching") {
			timers.set(key, setTimeout(run, delay));
			return;
		}
		timers.delete(key);
		void queryClient.refetchQueries(
			{ queryKey, exact: true, type: "active" },
			{ cancelRefetch: false },
		);
	};
	timers.set(key, setTimeout(run, delay));
}

/** A burst of events can lose several times in a row; each loss reads everything again. */
const LOST_EVENTS_COALESCE_MS = 400;

/**
 * Marks every query stale and reads the ones on the screen again, for `"Refresh"`: events were
 * lost, and nobody knows which ones. Coalesced like a change event, so that repeated losses while
 * a large folder is indexed do not keep its listing from ever finishing.
 */
export function refetchAfterLostEvents(queryClient: QueryClient) {
	void queryClient.invalidateQueries({ refetchType: "none" });
	for (const { queryKey } of queryClient.getQueryCache().findAll({ type: "active" })) {
		scheduleCoalescedRefetch(queryClient, queryKey, LOST_EVENTS_COALESCE_MS);
	}
}

/**
 * Event handler dispatcher with runtime validation
 *
 * Routes validated events to appropriate update functions.
 * Exported for testing.
 */
export function handleResourceEvent(
	event: Event,
	options: UseNormalizedQueryOptions<any>,
	queryKey: any[],
	queryClient: QueryClient,
	debug?: boolean,
) {
	const wireMethod = toWireMethod(options.query);
	if (event === "Refresh") {
		if (debug) {
			console.log(`[useNormalizedQuery] ${wireMethod} processing Refresh`);
		}
		refetchAfterLostEvents(queryClient);
		return;
	}
	// Skip string events (like "CoreStarted", "CoreShutdown")
	if (typeof event === "string") {
		return;
	}

	if (options.refetchOnResourceChange && isResourceEvent(event, options.resourceType)) {
		scheduleCoalescedRefetch(queryClient, queryKey);
		return;
	}

	const merge = () => mergeResourceEvent(event, options, queryKey, queryClient, debug);
	// A search decides by itself what matches, and running it again would clear its results.
	if (options.resourceType !== "file" || options.fetchPage || !isResourceEvent(event, "file")) {
		merge();
		return;
	}
	const mergeFiles = () => {
		const listed = rowIds(queryClient.getQueryData(queryKey));
		merge();
		// A scan can replace the ID of a file, which stays where it is.
		const aliases = "ResourceChanged" in event ? (event.ResourceChanged.metadata?.alternate_ids ?? []) : [];
		if (!listed || aliases.some((id) => listed.has(id))) return;
		const rows = rowIds(queryClient.getQueryData(queryKey)) ?? [];
		if ([...rows].some((id) => !listed.has(id))) scheduleOrderRefetch(queryClient, queryKey);
	};
	mergeFiles();
	repeatAfterFetch(queryClient, queryKey, mergeFiles);
}

function isResourceEvent(event: Exclude<Event, string>, resourceType: string): boolean {
	return (
		("ResourceChanged" in event && event.ResourceChanged.resource_type === resourceType) ||
		("ResourceChangedBatch" in event && event.ResourceChangedBatch.resource_type === resourceType) ||
		("ResourceDeleted" in event && event.ResourceDeleted.resource_type === resourceType)
	);
}

/** Merges a change into the cached answer of a query. */
function mergeResourceEvent(
	event: Exclude<Event, string>,
	options: UseNormalizedQueryOptions<any>,
	queryKey: any[],
	queryClient: QueryClient,
	debug?: boolean,
) {
	const wireMethod = toWireMethod(options.query);

	// Single resource changed - validate and process
	if ("ResourceChanged" in event) {
		const result = v.safeParse(ResourceChangedSchema, event);
		if (!result.success) {
			return;
		}

		const { resource_type, resource, metadata } =
			result.output.ResourceChanged;
		if (resource_type === options.resourceType) {
			if (debug) {
				console.log(
					`[useNormalizedQuery] ${wireMethod} processing ResourceChanged`,
					event,
				);
			}
			updateSingleResource(
				resource,
				metadata,
				queryKey,
				queryClient,
				options,
			);
		}
	}

	// Batch resource changed - validate and process
	else if ("ResourceChangedBatch" in event) {
		const result = v.safeParse(ResourceChangedBatchSchema, event);
		if (!result.success) {
			return;
		}

		const { resource_type, resources, metadata } =
			result.output.ResourceChangedBatch;

		if (
			resource_type === options.resourceType &&
			Array.isArray(resources)
		) {
			if (debug) {
				console.log(
					`[useNormalizedQuery] ${wireMethod} processing ResourceChangedBatch`,
					event,
				);
			}
			updateBatchResources(
				resources,
				metadata,
				options,
				queryKey,
				queryClient,
			);
		}
	}

	// Resource deleted - validate and process
	else if ("ResourceDeleted" in event) {
		const result = v.safeParse(ResourceDeletedSchema, event);
		if (!result.success) {
			return;
		}

		const { resource_type, resource_id } = result.output.ResourceDeleted;
		if (resource_type === options.resourceType) {
			if (debug) {
				console.log(
					`[useNormalizedQuery] ${wireMethod} processing ResourceDeleted`,
					event,
				);
			}
			deleteResource(resource_id, queryKey, queryClient);
		}
	}
}

function toWireMethod(query: string): string {
	invariant(query, "useNormalizedQuery requires a query method");

	if (query.startsWith("query:")) {
		return query;
	}

	invariant(
		!query.startsWith("action:"),
		"useNormalizedQuery only supports queries, remove the action prefix",
	);

	return `query:${query}`;
}

// Batch Filtering

type KnownDevice = Pick<Device, "id" | "slug" | "is_current">;

/** The devices of the query's library, as far as a `devices.list` query has loaded them. */
function knownDevices(queryClient: QueryClient, queryKey: readonly unknown[]): KnownDevice[] {
	return queryClient
		.getQueriesData<KnownDevice[]>({ queryKey: ["query:devices.list", queryKey[1]] })
		.flatMap(([, devices]) => (Array.isArray(devices) ? devices : []));
}

/**
 * Which device a path is on: `current`, a device id, `other` for one that is only
 * known not to be the current device, or null when nothing tells.
 *
 * The daemon calls its own device by its slug, by its id, `local` and, in older
 * tabs, `unknown-device`. A tab can also hold the slug from before a rename, which
 * no device answers to any more.
 */
function deviceOf(slug: string, devices: KnownDevice[], isLocal?: boolean): string | null {
	if (isLocal || slug === "local" || slug === "unknown-device") return "current";
	const device = devices.find((known) => known.slug === slug || known.id === slug);
	// The name and the daemon disagree on whether this is the current device.
	if (device?.is_current) return isLocal === false ? null : "current";
	return device?.id ?? (isLocal === false ? "other" : null);
}

/** Whether two paths are on different devices for certain. A name that tells nothing never rules a file out. */
function onDifferentDevices(a: string | null, b: string | null): boolean {
	if (a === null || b === null || a === b) return false;
	return a === "current" || b === "current" || (a !== "other" && b !== "other");
}

type ComparablePath = { device: string | null; volume: string; path: string };

/** A path as the daemon compares it: whole segments, inside one volume of one device. */
function comparablePath(
	path: WingPath | undefined,
	devices: KnownDevice[],
	isLocal?: boolean,
): ComparablePath | null {
	if (!path) return null;
	if ("Physical" in path) {
		const slashed = path.Physical.path.replace(/\\/g, "/");
		let end = slashed.length;
		while (end > 0 && slashed[end - 1] === "/") end--;
		const normalized = slashed.slice(0, end);
		// Windows paths do not tell upper from lower case.
		const isWindowsPath = /^[a-zA-Z]:(\/|$)/.test(normalized) || normalized.startsWith("//?/");
		return {
			device: deviceOf(path.Physical.device_slug, devices, isLocal),
			volume: "",
			path: isWindowsPath ? normalized.toLowerCase() : normalized,
		};
	}
	if ("Cloud" in path) {
		const { service, identifier } = path.Cloud;
		const segments = path.Cloud.path.split("/").filter(Boolean);
		return { device: null, volume: `${service}:${identifier}`, path: ["", ...segments].join("/") };
	}
	return null;
}

/**
 * Whether a file is in the folder `scope`, or anywhere below it.
 *
 * The file's own path decides. `alternate_paths` lists copies that can be in
 * other folders, so they only count when the file has a content address.
 */
function isInScope(
	file: any,
	scope: WingPath,
	includeDescendants: boolean,
	devices: KnownDevice[],
): boolean {
	const folder = comparablePath(scope, devices);
	if (!folder) return false;
	const own = comparablePath(file.wing_path, devices, file.is_local);
	const candidates: (ComparablePath | null)[] = own
		? [own]
		: (file.alternate_paths ?? []).map((path: WingPath) => comparablePath(path, devices));
	return candidates.some((candidate) => {
		if (candidate?.volume !== folder.volume || !candidate.path.startsWith(`${folder.path}/`)) {
			return false;
		}
		if (onDifferentDevices(candidate.device, folder.device)) return false;
		return includeDescendants || !candidate.path.slice(folder.path.length + 1).includes("/");
	});
}

/**
 * Keeps the resources of a change event that belong in the query
 *
 * ## Why This Exists
 *
 * Server-side filtering reduces events by 90%+, but can't split atomic batches.
 * If a batch has 100 files and 1 belongs to our scope, the entire batch is sent.
 * A batch can also hold files of several devices, some at the same path.
 * This client-side filter ensures only relevant resources are cached.
 *
 * ## The Critical Bug This Prevents
 *
 * Scenario: Viewing /Desktop, indexing creates batch with:
 * - /Desktop/file1.txt (direct child)
 * - /Desktop/Subfolder/file2.txt (grandchild)
 * - /server.log (another folder)
 *
 * Without filtering: All three appear in /Desktop view
 * With filtering: Only file1.txt appears, or both files of /Desktop when the
 * query includes descendants
 *
 * @param resources - Resources from batch event
 * @param options - Query options
 * @param devices - Devices of the library, to tell the same folder of two devices apart
 * @returns Filtered resources for this query scope
 *
 * Exported for testing
 */
export function filterBatchResources(
	resources: any[],
	options: UseNormalizedQueryOptions<any>,
	devices: KnownDevice[] = [],
): any[] {
	const { resourceId, resourceType, resourceFilter, pathScope, includeDescendants } = options;
	let filtered = resources;

	// Filter by resourceId (single-resource queries like file inspector)
	if (resourceId) {
		filtered = filtered.filter((r: any) => r.id === resourceId);
	}

	if (pathScope && resourceType === "file") {
		filtered = filtered.filter((r: any) =>
			isInScope(r, pathScope, includeDescendants ?? false, devices),
		);
	}

	return resourceFilter ? filtered.filter(resourceFilter) : filtered;
}

// Cache Update Functions

/**
 * Update a single resource using type-safe deep merge
 *
 * Exported for testing
 */
export function updateSingleResource<O>(
	resource: any,
	metadata: any,
	queryKey: any[],
	queryClient: QueryClient,
	options?: UseNormalizedQueryOptions<any>,
) {
	const noMergeFields = metadata?.no_merge_fields || [];
	const alternateIds: string[] = metadata?.alternate_ids || [];

	// Apply client-side filtering if options provided (same as batch)
	let resourcesToUpdate = [resource];
	if (options) {
		resourcesToUpdate = filterBatchResources(
			resourcesToUpdate,
			options,
			knownDevices(queryClient, queryKey),
		);
		if (resourcesToUpdate.length === 0) {
			// Resource was filtered out - may have moved out of scope, remove from cache
			for (const id of [resource.id, ...alternateIds]) {
				if (id) deleteResource(id, queryKey, queryClient);
			}
			return;
		}
	}

	queryClient.setQueryData<O>(queryKey, (oldData: any) => {
		if (!oldData) {
			// queryFn will deliver correct data. The { files: [...] } fallback assumes
			// list shape, which crashes single-resource queries like libraries.info.
			return undefined;
		}

		// Replace the old scan identity before the ordinary update path sees it.
		// Otherwise the persistent UUID is appended as a second file.
		const reconciled = reconcileAlternateIds(
			oldData,
			resource,
			alternateIds,
			noMergeFields,
		);
		if (Array.isArray(reconciled)) {
			return updateArrayCache(reconciled, resourcesToUpdate, noMergeFields) as O;
		}
		if (reconciled && typeof reconciled === "object") {
			return updateWrappedCache(reconciled, resourcesToUpdate, noMergeFields) as O;
		}

		return oldData;
	});
}

/**
 * Update batch resources with filtering and deep merge
 *
 * Exported for testing
 */
export function updateBatchResources<O>(
	resources: any[],
	metadata: any,
	options: UseNormalizedQueryOptions<any>,
	queryKey: any[],
	queryClient: QueryClient,
) {
	const noMergeFields = metadata?.no_merge_fields || [];

	// Apply client-side filtering (safety fallback)
	const filteredResources = filterBatchResources(
		resources,
		options,
		knownDevices(queryClient, queryKey),
	);

	const wireMethod = toWireMethod(options.query);
	if (options.debug) {
		console.log(
			`[useNormalizedQuery] ${wireMethod} BATCH: ${resources.length} total, ${filteredResources.length} after filter`,
		);
		if (filteredResources.length === 0 && resources.length > 0) {
			console.log(
				`[useNormalizedQuery] ${wireMethod} ALL FILTERED OUT! First resource:`,
				JSON.stringify(resources[0]?.wing_path),
				`pathScope:`,
				JSON.stringify(options.pathScope),
			);
		}
	}

	// A batch can contain moves both out of and into this listing.
	if (filteredResources.length < resources.length) {
		const matchedIds = new Set(filteredResources.map((resource) => resource.id));
		for (const resource of resources) {
			if (resource.id && !matchedIds.has(resource.id)) {
				deleteResource(resource.id, queryKey, queryClient);
			}
		}
	}
	if (filteredResources.length === 0) {
		return;
	}

	queryClient.setQueryData<O>(queryKey, (oldData: any) => {
		if (options.debug) {
			console.log(
				`[useNormalizedQuery] ${wireMethod} setQueryData: oldData has`,
				Array.isArray(oldData)
					? oldData.length
					: Object.keys(oldData || {}).join(","),
				`adding ${filteredResources.length} resources`,
			);
		}
		// If the query hasn't returned yet, seed the cache with the event data.
		// This handles the race where the subscription's buffer replay delivers
		// events before the initial query response arrives. Without this, the
		// events would be silently dropped and the UI stays empty.
		if (!oldData) {
			// The seed has the file-listing shape, so only file queries get one. A device or volume
			// list seeded this way became an object and crashed `.map` in its consumers.
			if (options.resourceType !== "file") return undefined;
			return {
				files: filteredResources,
				total_count: filteredResources.length,
				has_more: false,
			} as O;
		}

		// Handle array responses
		if (Array.isArray(oldData)) {
			return updateArrayCache(
				oldData,
				filteredResources,
				noMergeFields,
			) as O;
		}

		// Handle wrapped responses { files: [...] }
		if (oldData && typeof oldData === "object") {
			return updateWrappedCache(
				oldData,
				filteredResources,
				noMergeFields,
			) as O;
		}

		return oldData;
	});
}

/**
 * Delete a resource from cache
 *
 * Exported for testing
 */
export function deleteResource<O>(
	resourceId: string,
	queryKey: any[],
	queryClient: QueryClient,
) {
	queryClient.setQueryData<O>(queryKey, (oldData: any) => {
		if (!oldData) return oldData;

		if (Array.isArray(oldData)) {
			return oldData.filter((item: any) => item.id !== resourceId) as O;
		}

		if (oldData && typeof oldData === "object") {
			const arrayField = Object.keys(oldData).find((key) =>
				Array.isArray((oldData as any)[key]),
			);

			if (arrayField) {
				return {
					...oldData,
					[arrayField]: (oldData as any)[arrayField].filter(
						(item: any) => item.id !== resourceId,
					),
				};
			}
		}

		return oldData;
	});
}

// Cache Update Helpers

/**
 * Update array cache (direct array response)
 */
export function reconcileAlternateIds(
	oldData: any,
	resource: any,
	alternateIds: string[],
	noMergeFields: string[],
): any {
	if (!resource?.id || alternateIds.length === 0 || !oldData) return oldData;
	const aliases = new Set(alternateIds);
	const replace = (items: any[]) => {
		const updated = items.map((item) =>
			aliases.has(item?.id) ? safeMerge(item, resource, noMergeFields) : item,
		);
		// A fresh listing may have arrived between the scan and the event.
		const seen = new Set<string>();
		return updated.filter((item) => {
			if (!item?.id || !aliases.has(item.id) && item.id !== resource.id) return true;
			if (seen.has(item.id)) return false;
			seen.add(item.id);
			return true;
		});
	};
	if (Array.isArray(oldData)) return replace(oldData);
	if (aliases.has(oldData.id)) return safeMerge(oldData, resource, noMergeFields);
	const field = Object.keys(oldData).find((key) => Array.isArray(oldData[key]));
	return field ? { ...oldData, [field]: replace(oldData[field]) } : oldData;
}

function updateArrayCache(
	oldData: any[],
	newResources: any[],
	noMergeFields: string[],
): any[] {
	const newData = [...oldData];
	const seenIds = new Set();

	// Update existing items by ID
	for (let i = 0; i < newData.length; i++) {
		const item: any = newData[i];
		const match = newResources.find((r: any) => r.id === item.id);
		if (match) {
			newData[i] = safeMerge(item, match, noMergeFields);
			seenIds.add(match.id);
		}
	}

	// Handle Content entries that represent the same file as an existing Physical entry
	// When content identification happens, a new Content entry is created with a different ID
	// We need to merge it into the existing Physical entry by matching paths
	for (const resource of newResources) {
		if (!seenIds.has(resource.id) && resource.wing_path?.Content) {
			// Try to find existing Physical entry by matching alternate_paths
			const physicalPath = resource.alternate_paths?.find(
				(p: any) => p.Physical,
			)?.Physical?.path;
			if (physicalPath) {
				const existingIndex = newData.findIndex((item: any) => {
					const itemPath =
						item.wing_path?.Physical?.path ||
						item.alternate_paths?.find((p: any) => p.Physical)
							?.Physical?.path;
					return itemPath === physicalPath;
				});

				if (existingIndex !== -1) {
					// Merge Content entry into existing Physical entry
					newData[existingIndex] = safeMerge(
						newData[existingIndex],
						resource,
						noMergeFields,
					);
					seenIds.add(resource.id);
				}
			}
		}
	}

	// Append new items (excluding Content paths that didn't match an existing entry)
	for (const resource of newResources) {
		if (!seenIds.has(resource.id)) {
			// For Content paths: only add if they don't belong to an existing Physical entry
			// Content paths without matching Physical entries are either:
			// 1. Files moved into this directory (have alternate_paths but no match) → ADD
			// 2. Metadata updates for files elsewhere (no relevant alternate_paths) → SKIP
			if (resource.wing_path?.Content) {
				// Skip if no alternate_paths (pure metadata update)
				if (
					!resource.alternate_paths ||
					resource.alternate_paths.length === 0
				) {
					continue;
				}
				// Otherwise, this is a real file that belongs here - add it
			}
			newData.push(resource);
		}
	}

	return newData;
}

/**
 * Update wrapped cache ({ files: [...], locations: [...], etc. })
 */
function updateWrappedCache(
	oldData: any,
	newResources: any[],
	noMergeFields: string[],
): any {
	// First check: if oldData has an id that matches incoming, merge directly
	// This handles single object responses like files.by_id
	const match = newResources.find((r: any) => r.id === oldData.id);
	if (match) {
		return safeMerge(oldData, match, noMergeFields);
	}

	// Second check: wrapped responses like { files: [...] }
	const arrayField = Object.keys(oldData).find((key) =>
		Array.isArray(oldData[key]),
	);

	if (arrayField) {
		const array = [...oldData[arrayField]];
		const seenIds = new Set();

		// Update existing by ID
		for (let i = 0; i < array.length; i++) {
			const item: any = array[i];
			const match = newResources.find((r: any) => r.id === item.id);
			if (match) {
				array[i] = safeMerge(item, match, noMergeFields);
				seenIds.add(match.id);
			}
		}

		// Handle Content entries that represent the same file as an existing Physical entry
		for (const resource of newResources) {
			if (!seenIds.has(resource.id) && resource.wing_path?.Content) {
				// Try to find existing Physical entry by matching alternate_paths
				const physicalPath = resource.alternate_paths?.find(
					(p: any) => p.Physical,
				)?.Physical?.path;
				if (physicalPath) {
					const existingIndex = array.findIndex((item: any) => {
						const itemPath =
							item.wing_path?.Physical?.path ||
							item.alternate_paths?.find((p: any) => p.Physical)
								?.Physical?.path;
						return itemPath === physicalPath;
					});

					if (existingIndex !== -1) {
						// Merge Content entry into existing Physical entry
						array[existingIndex] = safeMerge(
							array[existingIndex],
							resource,
							noMergeFields,
						);
						seenIds.add(resource.id);
					}
				}
			}
		}

		// Append new items (excluding Content paths that didn't match an existing entry)
		for (const resource of newResources) {
			if (!seenIds.has(resource.id)) {
				// For Content paths: only add if they don't belong to an existing Physical entry
				// Content paths without matching Physical entries are either:
				// 1. Files moved into this directory (have alternate_paths but no match) → ADD
				// 2. Metadata updates for files elsewhere (no relevant alternate_paths) → SKIP
				if (resource.wing_path?.Content) {
					// Skip if no alternate_paths (pure metadata update)
					if (
						!resource.alternate_paths ||
						resource.alternate_paths.length === 0
					) {
						continue;
					}
					// Otherwise, this is a real file that belongs here - add it
				}

				// Check if resource already exists in the array (by ID)
				const alreadyExists = array.some(
					(item: any) => item.id === resource.id,
				);

				if (alreadyExists) {
					continue;
				}

				// New resource - append it
				array.push(resource);
			}
		}

		return { ...oldData, [arrayField]: array };
	}

	return oldData;
}

/**
 * Safe deep merge for resource updates
 *
 * Arrays are REPLACED (not concatenated) because:
 * - sidecars: Server sends complete list, duplicating would corrupt data
 * - alternate_paths: Same - server is authoritative
 * - tags: Same pattern
 *
 * Only nested objects are deep merged (like content_identity).
 *
 * Exported for testing
 */
export function safeMerge(
	existing: any,
	incoming: any,
	noMergeFields: string[] = [],
): any {
	// Handle null/undefined
	if (incoming === null || incoming === undefined) {
		return existing !== null && existing !== undefined
			? existing
			: incoming;
	}
	if (existing === null || existing === undefined) {
		return incoming;
	}

	// Shallow merge with incoming winning, but deep merge nested objects
	const result: any = { ...existing };

	for (const key of Object.keys(incoming)) {
		const incomingVal = incoming[key];
		const existingVal = (existing as any)[key];

		// noMergeFields: incoming always wins
		if (noMergeFields.includes(key)) {
			result[key] = incomingVal;
		}
		// Arrays: replace entirely (don't concatenate)
		else if (Array.isArray(incomingVal)) {
			result[key] = incomingVal;
		}
		// Nested objects: deep merge recursively
		else if (
			incomingVal !== null &&
			typeof incomingVal === "object" &&
			existingVal !== null &&
			typeof existingVal === "object" &&
			!Array.isArray(existingVal)
		) {
			result[key] = safeMerge(existingVal, incomingVal, noMergeFields);
		}
		// Primitives: incoming wins
		else {
			result[key] = incomingVal;
		}
	}

	return result;
}
