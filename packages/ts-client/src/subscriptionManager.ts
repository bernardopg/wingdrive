/**
 * Subscription Manager - Multiplexes event subscriptions
 *
 * Problem: Each useNormalizedQuery creates its own subscription, causing:
 * - Hundreds of subscriptions during render cycles
 * - Rapid subscribe/unsubscribe churn
 * - Multiple subscriptions with identical filters
 *
 * Solution: Pool subscriptions by filter signature:
 * - One backend subscription serves many hooks
 * - Reference counting prevents premature cleanup
 * - Automatic cleanup when last listener unsubscribes
 */

import type { Transport } from "./transport";
import { isWantedEvent, RESOURCE_EVENTS } from "./event-filter";
import type { Event } from "./generated/types";

interface EventFilter {
	library_id?: string;
	resource_type?: string;
	path_scope?: any;
	include_descendants?: boolean;
	event_types?: readonly string[];
}

interface SubscriptionEntry {
	/** Cleanup function from transport */
	unsubscribe: () => void;
	/** All listeners for this subscription */
	listeners: Set<(event: Event) => void>;
	/** Reference count (number of hooks using this) */
	refCount: number;
}

export class SubscriptionManager {
	private subscriptions = new Map<string, SubscriptionEntry>();
	private pendingSubscriptions = new Map<string, Promise<SubscriptionEntry>>();
	private transport: Transport;

	constructor(transport: Transport) {
		this.transport = transport;
	}

	/**
	 * Generate stable key for filter
	 * Same filters = same key = shared subscription
	 */
	private getFilterKey(filter: EventFilter): string {
		return JSON.stringify({
			library_id: filter.library_id ?? null,
			resource_type: filter.resource_type ?? null,
			path_scope: filter.path_scope ?? null,
			include_descendants: filter.include_descendants ?? false,
			event_types: filter.event_types ?? [],
		});
	}

	/**
	 * Subscribe to filtered events
	 * Reuses existing subscription if filter matches
	 * Handles concurrent subscription requests for the same filter
	 */
	async subscribe(
		filter: EventFilter,
		callback: (event: Event) => void,
	): Promise<() => void> {
		const key = this.getFilterKey(filter);

		// Check if subscription already exists
		let entry = this.subscriptions.get(key);
		if (entry) {
			entry.listeners.add(callback);
			entry.refCount++;
			return this.createCleanup(key, callback);
		}

		// Check if subscription is being created (concurrent request)
		const pending = this.pendingSubscriptions.get(key);
		if (pending) {
			// Wait for the in-progress subscription to complete
			entry = await pending;
			entry.listeners.add(callback);
			entry.refCount++;
			return this.createCleanup(key, callback);
		}

		// Create new subscription.
		// The initial callback is added to listeners BEFORE transport.subscribe()
		// so that buffered events replayed during subscription setup are not lost.
		const subscriptionPromise = this.createSubscription(key, filter, callback);
		this.pendingSubscriptions.set(key, subscriptionPromise);

		try {
			entry = await subscriptionPromise;
			entry.refCount++;
			return this.createCleanup(key, callback);
		} catch (error) {
			const failed = this.subscriptions.get(key);
			if (failed && failed.refCount === 0) {
				this.subscriptions.delete(key);
			}
			throw error;
		} finally {
			this.pendingSubscriptions.delete(key);
		}
	}

	private async createSubscription(
		key: string,
		filter: EventFilter,
		initialCallback: (event: Event) => void,
	): Promise<SubscriptionEntry> {
		const eventTypes = [...(filter.event_types ?? RESOURCE_EVENTS)];

		// Pre-create the entry with the initial listener so that events
		// replayed by the daemon during transport.subscribe() are captured.
		const entry: SubscriptionEntry = {
			unsubscribe: () => {},
			listeners: new Set([initialCallback]),
			refCount: 0,
		};

		this.subscriptions.set(key, entry);

		const unsubscribe = await this.transport.subscribe(
			(event) => {
				// Broadcast event to all listeners
				const currentEntry = this.subscriptions.get(key);
				if (currentEntry && isWantedEvent(event, filter)) {
					currentEntry.listeners.forEach((listener) => listener(event));
				}
			},
			{
				event_types: eventTypes,
				filter: {
					resource_type: filter.resource_type,
					path_scope: filter.path_scope,
					library_id: filter.library_id,
					include_descendants: filter.include_descendants,
				},
			},
		);

		entry.unsubscribe = unsubscribe;
		return entry;
	}

	private createCleanup(
		key: string,
		callback: (event: Event) => void,
	): () => void {
		return () => {
			const currentEntry = this.subscriptions.get(key);
			if (!currentEntry) {
				return;
			}

			currentEntry.listeners.delete(callback);
			currentEntry.refCount--;

			if (currentEntry.refCount === 0) {
				currentEntry.unsubscribe();
				this.subscriptions.delete(key);
			}
		};
	}

	/**
	 * Get stats for debugging
	 */
	getStats() {
		return {
			activeSubscriptions: this.subscriptions.size,
			subscriptions: Array.from(this.subscriptions.entries()).map(
				([key, entry]) => ({
					key,
					refCount: entry.refCount,
					listenerCount: entry.listeners.size,
				}),
			),
		};
	}

	/**
	 * Force cleanup all subscriptions (for testing/cleanup)
	 */
	destroy() {
		this.subscriptions.forEach((entry) => entry.unsubscribe());
		this.subscriptions.clear();
	}
}
