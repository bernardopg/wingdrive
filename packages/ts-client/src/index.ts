/**
 * @wingdrive/ts-client - Type-safe TypeScript client for WingDrive
 *
 * This package provides a complete type-safe interface to the WingDrive core,
 * automatically generated from the Rust core types using Specta.
 *
 * @example Basic Client Usage
 * ```typescript
 * import { WingDriveClient } from '@wingdrive/ts-client';
 *
 * // Create client (Tauri)
 * const client = WingDriveClient.fromTauri(invoke, listen);
 *
 * // Direct API calls (type-safe!)
 * const libraries = await client.execute('query:libraries.list', {});
 * ```
 *
 * @example React Hooks Usage
 * ```typescript
 * import { WingDriveProvider, useLibraryQuery, useCoreMutation } from '@wingdrive/ts-client/hooks';
 *
 * function App() {
 *   return (
 *     <WingDriveProvider client={client}>
 *       <FileExplorer />
 *     </WingDriveProvider>
 *   );
 * }
 *
 * function FileExplorer() {
 *   const { data: files } = useLibraryQuery({
 *     type: 'files.directory_listing',
 *     input: { path: '/' }
 *   });
 *
 *   const createTag = useCoreMutation('tags.create');
 *
 *   return <div>{files?.entries.map(f => f.name)}</div>;
 * }
 * ```
 */

// Core client
export { backgroundSearch } from "./backgroundSearch";
export { WingDriveClient } from "./client";
export type { Transport } from "./transport";
export {
	UnixSocketTransport,
	TauriTransport,
	HttpTransport,
} from "./transport";
export { SubscriptionManager } from "./subscriptionManager";

// Event filtering utilities
export {
	DEFAULT_EVENT_SUBSCRIPTION,
	NOISY_EVENTS,
	RESOURCE_EVENTS,
	eventName,
	isWantedEvent,
	type EventOf,
	type EventVariant,
} from "./event-filter";

// React hooks (requires @tanstack/react-query peer dependency)
export * from "./hooks";

// Zustand stores
export * from "./stores/sidebar";
export * from "./stores/viewPreferences";
export * from "./stores/sortPreferences";
export * from "./stores/syncPreferences";

// Device and volume utilities
export * from "./deviceIcons";
export * from "./volumeIcons";

// Virtual file system utilities
export * from "./virtualFiles";

// File utilities
export * from "./fileUtils";

// Preview URLs of sidecars
export * from "./sidecarUrl";

// State of paired devices
export * from "./deviceHealth";

// Notification and sound rules for finished jobs
export * from "./jobAlerts";

// The end of a job whose event was lost
export * from "./jobEnd";

// Why a pairing failed
export * from "./pairingProblem";

// What a paired device may see, and the questions that wait for an answer
export * from "./libraryAccess";

// All auto-generated types
export * from "./generated/types";
