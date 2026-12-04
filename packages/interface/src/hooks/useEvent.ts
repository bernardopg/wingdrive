import { useEffect, useRef } from 'react';
import { useWingDriveClient } from '../contexts/WingDriveContext';

/**
 * Subscribe to core events
 *
 * Opens a daemon subscription for the given event types, the way `VolumeBar`
 * and `useWaitForJob` do. This hook used to listen for a `wingdrive-event`
 * client event that nothing emits, so its handlers only ran in tests.
 *
 * @param eventType - The event type, or types, to listen for (e.g., "JobCompleted");
 *   an empty string listens to every event
 * @param handler - Callback when event is received; the latest one is always used
 */
export function useEvent(eventType: string | string[], handler: (event: any) => void) {
	const client = useWingDriveClient();
	const handlerRef = useRef(handler);
	handlerRef.current = handler;
	const types = (Array.isArray(eventType) ? eventType : [eventType]).filter(Boolean);
	const key = types.join(',');

	useEffect(() => {
		if (!client) return;

		const wanted = key ? key.split(',') : [];
		let unsubscribe: (() => void) | undefined;
		let cancelled = false;

		const handleEvent = (event: any) => {
			// Events come as { EventName: { ...data } } not { type: "EventName", ...data }
			if (!event || typeof event !== 'object') return;
			if (wanted.length === 0 || wanted.some((type) => type in event)) {
				handlerRef.current(event);
			}
		};

		client
			.subscribeFiltered(
				{
					event_types: wanted,
					// A key of its own, so this is not multiplexed with resource subscriptions
					resource_type: undefined,
					path_scope: undefined,
					library_id: undefined
				},
				handleEvent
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

/**
 * Subscribe to all core events
 */
export function useAllEvents(handler: (event: any) => void) {
	return useEvent('', handler);
}
