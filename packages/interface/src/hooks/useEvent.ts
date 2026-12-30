import type { Event, EventOf, EventVariant } from '@wingdrive/ts-client';
import { useEffect, useRef } from 'react';
import { useWingDriveClient } from '../contexts/WingDriveContext';

/**
 * Subscribe to core events
 *
 * Opens a daemon subscription for the given event types, the way `VolumeBar`
 * and `useWaitForJob` do. This hook used to listen for a `wingdrive-event`
 * client event that nothing emits, so its handlers only ran in tests.
 *
 * Lost events (`"Refresh"`) need no handler when the event only says that a query is out of
 * date: `WingDriveProvider` reads all queries again.
 *
 * @param eventType - The event type, or types, to listen for (e.g., "JobCompleted")
 * @param handler - Callback when event is received; the latest one is always used
 */
export function useEvent<V extends EventVariant>(eventType: V | readonly V[], handler: (event: EventOf<V>) => void) {
	useSubscription(typeof eventType === 'string' ? [eventType] : eventType, handler as (event: Event) => void);
}

/**
 * Subscribe to all core events
 */
export function useAllEvents(handler: (event: Event) => void) {
	useSubscription(ALL, handler);
}

/** The daemon and the client read an empty list as every event. */
const ALL: readonly EventVariant[] = [];

function useSubscription(eventTypes: readonly EventVariant[], handler: (event: Event) => void) {
	const client = useWingDriveClient();
	const handlerRef = useRef(handler);
	handlerRef.current = handler;
	const key = eventTypes.join(',');

	useEffect(() => {
		if (!client) return;

		let unsubscribe: (() => void) | undefined;
		let cancelled = false;

		client
			.subscribeFiltered({ event_types: (key ? key.split(',') : []) as EventVariant[] }, (event) =>
				handlerRef.current(event)
			)
			.then((unsub) => {
				if (cancelled) unsub();
				else unsubscribe = unsub;
			})
			.catch(() => {});

		return () => {
			cancelled = true;
			unsubscribe?.();
		};
	}, [key, client]);
}
