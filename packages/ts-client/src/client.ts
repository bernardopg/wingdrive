import type { Transport } from "./transport";
import { UnixSocketTransport, TcpSocketTransport, TauriTransport } from "./transport";
import type { EventOf, EventVariant, RESOURCE_EVENTS } from "./event-filter";
import type { Event } from "./generated/types";

import { SubscriptionManager } from "./subscriptionManager";

/**
 * Simple event emitter for browser compatibility
 */
class SimpleEventEmitter {
	private listeners: Map<string, Set<Function>> = new Map();

	on(event: string, listener: Function) {
		if (!this.listeners.has(event)) {
			this.listeners.set(event, new Set());
		}
		this.listeners.get(event)!.add(listener);
	}

	emit(event: string, ...args: any[]) {
		const listeners = this.listeners.get(event);
		if (listeners) {
			listeners.forEach((listener) => listener(...args));
		}
	}

	once(event: string, listener: Function) {
		const onceWrapper = (...args: any[]) => {
			listener(...args);
			this.off(event, onceWrapper);
		};
		this.on(event, onceWrapper);
	}

	off(event: string, listener: Function) {
		const listeners = this.listeners.get(event);
		if (listeners) {
			listeners.delete(listener);
		}
	}
}

/**
 * Type-safe TypeScript client for WingDrive
 *
 * This client mirrors the Swift client architecture with:
 * - Namespaced APIs (libraries, files, jobs, etc.)
 * - Type-safe operations using generated types
 * - Library context management
 * - Event subscription system
 */
export class WingDriveClient extends SimpleEventEmitter {
	private transport: Transport;
	private currentLibraryId: string | null = null;
	private subscriptionManager: SubscriptionManager;

	constructor(transport: Transport) {
		super();
		this.transport = transport;
		this.subscriptionManager = new SubscriptionManager(transport);
	}

	/**
	 * Create client for Bun/Node.js using Unix socket
	 */
	static fromSocket(socketPath: string): WingDriveClient {
		return new WingDriveClient(new UnixSocketTransport(socketPath));
	}

	/**
	 * Create client for Bun/Node.js using TCP socket
	 * @param socketAddr - TCP address (e.g., "127.0.0.1:6969")
	 */
	static fromTcpSocket(socketAddr: string): WingDriveClient {
		return new WingDriveClient(new TcpSocketTransport(socketAddr));
	}

	/**
	 * Create client for Tauri using IPC
	 */
	static fromTauri(
		invoke: (cmd: string, args?: any) => Promise<any>,
		listen: (
			event: string,
			handler: (event: any) => void,
		) => Promise<() => void>,
	): WingDriveClient {
		const client = new WingDriveClient(new TauriTransport(invoke, listen));
		client.setupEventLogging();
		return client;
	}

	/**
	 * Setup global event logging (logs each event once)
	 */
	private setupEventLogging() {
		// Event logging removed for production - enable in debug mode if needed
	}

	// MARK: - Library Context Management

	/**
	 * Get the currently active library ID
	 */
	getCurrentLibraryId(): string | null {
		return this.currentLibraryId;
	}

	/**
	 * Set the currently active library
	 * @param emitEvent - Whether to emit library-changed event (default: true). Set to false when already triggered by external event.
	 */
	setCurrentLibrary(libraryId: string, emitEvent: boolean = true): void {
		if (this.currentLibraryId !== libraryId) {
			this.currentLibraryId = libraryId;
			this.emit("library-selection");
		}

		// Emit a library-changed event that hooks can listen to (unless already triggered externally)
		if (emitEvent) {
			this.emit("library-changed", libraryId);
		}
	}

	/**
	 * Clear the currently active library
	 */
	clearCurrentLibrary(): void {
		if (this.currentLibraryId === null) return;
		this.currentLibraryId = null;
		this.emit("library-selection");
	}

	/**
	 * Switch to a library by ID
	 * Verifies the library exists before switching
	 */
	async switchToLibrary(libraryId: string): Promise<void> {
		// Verify library exists by calling the query directly
		const libraries = await this.execute<{}, any[]>(
			"query:libraries.list",
			{},
		);
		const libraryExists = libraries.some(
			(lib: any) => lib.id === libraryId,
		);

		if (!libraryExists) {
			throw new Error(`Library with ID '${libraryId}' not found`);
		}

		this.setCurrentLibrary(libraryId);
	}

	/**
	 * Get information about the currently active library
	 */
	async getCurrentLibraryInfo() {
		const libraryId = this.getCurrentLibraryId();
		if (!libraryId) return null;

		const libraries = await this.execute<{}, any[]>(
			"query:libraries.list",
			{},
		);
		return libraries.find((lib: any) => lib.id === libraryId) ?? null;
	}

	/**
	 * Require a current library or throw
	 * @internal
	 */
	requireCurrentLibrary(): string {
		const libraryId = this.getCurrentLibraryId();
		if (!libraryId) {
			throw new Error(
				"This operation requires an active library. Use switchToLibrary() first.",
			);
		}
		return libraryId;
	}

	// MARK: - Core Execution Methods

	/**
	 * Execute a wire method with the given input
	 * This is the low-level method used by TanStack Query hooks
	 */
	async execute<I, O>(wireMethod: string, input: I, libraryId = this.currentLibraryId): Promise<O> {
		// Determine if this is a query or action based on wire method prefix
		const isQuery = wireMethod.startsWith("query:");
		const isAction = wireMethod.startsWith("action:");

		if (!isQuery && !isAction) {
			throw new Error(`Invalid wire method: ${wireMethod}`);
		}

		const request = isQuery
			? {
					Query: {
						method: wireMethod,
						library_id: libraryId,
						payload: input,
					},
				}
			: {
					Action: {
						method: wireMethod,
						library_id: libraryId,
						payload: input,
					},
				};

		const response = await this.transport.sendRequest(request);

		// Handle different response formats
		if ("JsonOk" in response) {
			return response.JsonOk;
		} else if ("json" in response) {
			// Wire protocol uses lowercase "json" for success
			return response.json;
		} else if ("Error" in response || "error" in response) {
			const error = response.Error || response.error;
			throw new Error(describeDaemonError(error));
		} else {
			throw new Error(`Unexpected response: ${JSON.stringify(response)}`);
		}
	}

	/**
	 * Subscribe to events from the daemon
	 */
	async subscribe(callback?: (event: Event) => void): Promise<() => void> {
		const unlisten = await this.transport.subscribe((event) => {
			if (callback) {
				callback(event);
			}
		});

		return unlisten;
	}

	/**
	 * Subscribe to filtered events from the daemon
	 * Uses subscription manager to multiplex connections
	 *
	 * The callback gets only the events that the filter names, and its type says so. Without
	 * `event_types` these are the changes of records and `"Refresh"`, which says that events were
	 * lost. `WingDriveProvider` reads all queries again then. A handler that keeps something else
	 * from events asks for `"Refresh"` and reads it again itself.
	 */
	async subscribeFiltered<V extends EventVariant = (typeof RESOURCE_EVENTS)[number]>(
		filter: {
			resource_type?: string;
			path_scope?: import("./generated/types").WingPath;
			library_id?: string;
			include_descendants?: boolean;
			event_types?: readonly V[];
		},
		callback: (event: EventOf<V>) => void,
	): Promise<() => void> {
		// The manager drops every event that the filter does not name.
		return this.subscriptionManager.subscribe(filter, callback as (event: Event) => void);
	}

	/**
	 * Get subscription manager stats for debugging
	 */
	getSubscriptionStats() {
		return this.subscriptionManager.getStats();
	}

	/**
	 * Ping the daemon to test connectivity
	 */
	async ping(): Promise<void> {
		const response = await this.transport.sendRequest("Ping");

		if (response === "Pong") {
			console.log("Ping successful!");
		} else {
			throw new Error(
				`Unexpected ping response: ${JSON.stringify(response)}`,
			);
		}
	}
}

// Export all types for convenience
export * from "./generated/types";

/**
 * Readable text for a daemon error. Errors arrive as an enum such as
 * `{"OperationFailed": "Invalid input: ..."}`; the variant's message is what a
 * person needs, not the JSON around it.
 */
export function describeDaemonError(error: unknown): string {
	if (typeof error === "string") return error;
	if (error && typeof error === "object") {
		const entries = Object.entries(error);
		if (entries.length === 1) {
			const [kind, detail] = entries[0];
			if (typeof detail === "string") return detail;
			if (detail == null) return kind;
		}
	}
	return JSON.stringify(error);
}
