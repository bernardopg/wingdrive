/**
 * Event filtering utilities
 *
 * Extracts event variant names from the auto-generated Event type
 * to avoid hardcoding them in subscription requests.
 */

import type { Event } from "./generated/types";

/**
 * Extract event variant name from an Event union member
 */
type ExtractEventVariant<T> = T extends string
	? T
	: T extends Record<string, any>
		? keyof T extends string
			? keyof T
			: never
		: never;

/**
 * All possible event variant names extracted from the Event type
 */
export type EventVariant = ExtractEventVariant<Event>;

/**
 * The events with these names. An event without data, such as `"Refresh"`, is the name itself and
 * not an object, so `"JobCompleted" in event` does not compile while one of them is possible.
 */
export type EventOf<V extends EventVariant> = V extends Extract<Event, string>
	? V
	: Extract<Event, Record<V, unknown>>;

/** The name of an event, with or without data. */
export function eventName(event: Event): EventVariant {
	return typeof event === "string" ? event : (Object.keys(event)[0] as EventVariant);
}

/** What a subscription without `event_types` asks for: changed records, and lost events. */
export const RESOURCE_EVENTS = [
	"ResourceChanged",
	"ResourceChangedBatch",
	"ResourceDeleted",
	"Refresh",
] as const satisfies readonly EventVariant[];

/**
 * Whether a subscription asked for an event: by its name, and by the kind of record when the
 * event is about one.
 *
 * The daemon already leaves out the rest for the desktop app. The browser shares one stream of
 * all events between its subscriptions, so there this is the only filter. A path scope is not
 * checked here: the query that has one compares the paths itself.
 */
export function isWantedEvent(
	event: Event,
	{ event_types = RESOURCE_EVENTS, resource_type }: { event_types?: readonly string[]; resource_type?: string },
): boolean {
	const name = eventName(event);
	// An empty list asks for every event.
	if (event_types.length > 0 && !event_types.includes(name)) return false;
	if (!resource_type || typeof event === "string") return true;
	const data = (event as Record<string, { resource_type?: string } | undefined>)[name];
	return data?.resource_type === undefined || data.resource_type === resource_type;
}

/**
 * Default event subscription list - excludes noisy events
 *
 * Subscribes to all lifecycle events, including JobProgress for the job
 * manager's progress bars, but filters out:
 * - LogMessage: Too spammy (every INFO log becomes an event)
 * - IndexingProgress: Too frequent (use polling for indexing status)
 *
 * The desktop shell keeps the same list in `get_default_event_subscription`
 * (apps/tauri/src-tauri/src/main.rs); a Rust test fails when they differ.
 */
export const DEFAULT_EVENT_SUBSCRIPTION: EventVariant[] = [
	// Core lifecycle
	"CoreStarted",
	"CoreShutdown",
	// Library events
	"LibraryCreated",
	"LibraryOpened",
	"LibraryClosed",
	"LibraryDeleted",
	"LibraryStatisticsUpdated",
	// Entry events
	"EntryCreated",
	"EntryModified",
	"EntryDeleted",
	"EntryMoved",
	// Raw filesystem changes
	"FsRawChange",
	// Volume events
	"VolumeAdded",
	"VolumeRemoved",
	"VolumeUpdated",
	"VolumeSpeedTested",
	"VolumeMountChanged",
	"VolumeError",
	// Job lifecycle
	"JobQueued",
	"SearchResultsReady",
	"JobStarted",
	"JobProgress",
	"JobCompleted",
	"JobFailed",
	"JobCancelled",
	"JobPaused",
	"JobResumed",
	// Indexing lifecycle (no progress spam)
	"IndexingStarted",
	"IndexingCompleted",
	"IndexingFailed",
	// Device events
	"DeviceConnected",
	"DeviceDisconnected",
	// Resource events (normalized cache updates)
	"ResourceChanged",
	"ResourceChangedBatch",
	"ResourceDeleted",
	// Legacy compatibility events
	"LocationAdded",
	"LocationRemoved",
	"FilesIndexed",
	"ThumbnailsGenerated",
	"FileOperationCompleted",
	"FilesModified",
	// Wingdrop offers and their outcome
	"WingdropOffered",
	"WingdropUpdated",
	"WingdropSendUpdated",
	"WingdropTrustChanged",
	"WingdropHistoryCleared",
	// Which devices are paired, and whether both sides know it
	"PairedDevicesChanged",
	// What paired devices may see, and what they ask
	"AccessChanged",
	"AccessRequested",
];

/**
 * Noisy events that are excluded from the default subscription
 */
export const NOISY_EVENTS: EventVariant[] = [
	"IndexingProgress",
];
