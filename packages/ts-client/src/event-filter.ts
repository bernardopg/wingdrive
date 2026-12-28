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
