import { useState, useEffect } from 'react';
import type { SyncActivityType } from '@wingdrive/ts-client';
import { useLibraryQuery, useWingDriveClient } from '../../../contexts/WingDriveContext';
import { useEvent } from '../../../hooks/useEvent';
import type { SyncPeerActivity, SyncActivity, SyncState } from '../types';
import { i18n } from '../../../i18n';

interface SyncMonitorState {
	currentState: SyncState;
	peers: SyncPeerActivity[];
	recentActivity: SyncActivity[];
	errorCount: number;
	hasActivity: boolean;
}

export function useSyncMonitor() {
	const [state, setState] = useState<SyncMonitorState>({
		currentState: 'Uninitialized',
		peers: [],
		recentActivity: [],
		errorCount: 0,
		hasActivity: false,
	});

	const client = useWingDriveClient();
	const { data, dataUpdatedAt } = useLibraryQuery({
		type: 'sync.activity',
		input: {},
	});

	useEffect(() => {
		if (data) {
			const stateValue = data.currentState;
			let normalizedState: SyncState;

			if (typeof stateValue === 'string') {
				normalizedState = stateValue as SyncState;
			} else if (typeof stateValue === 'object' && stateValue !== null) {
				if ('Backfilling' in stateValue) {
					normalizedState = 'Backfilling';
				} else if ('CatchingUp' in stateValue) {
					normalizedState = 'CatchingUp';
				} else {
					normalizedState = 'Uninitialized';
				}
			} else {
				normalizedState = 'Uninitialized';
			}

			setState((prev) => ({
				...prev,
				currentState: normalizedState,
				peers: data.peers.map((p: any): SyncPeerActivity => ({
					deviceId: p.deviceId,
					deviceName: p.deviceName,
					isOnline: p.isOnline,
					lastSeen: p.lastSeen,
					entriesReceived: p.entriesReceived,
					bytesReceived: p.bytesReceived,
					bytesSent: p.bytesSent,
					watermarkLagMs: p.watermarkLagMs,
				})),
				errorCount: data.errorCount,
				hasActivity: data.peers.some((p: any) => p.isOnline),
			}));
		}
		// Each answer counts, also one that equals the last: events changed the state in between, and
		// the one that changed it back can be lost.
	}, [data, dataUpdatedAt]);

	/** The newest 50 of what happened since the window opened. The core keeps no such list. */
	const addActivity = (activity: SyncActivity) => ({ recentActivity }: SyncMonitorState) => ({
		recentActivity: [activity, ...recentActivity.slice(0, 49)],
	});

	useEvent(
		['SyncStateChanged', 'SyncActivity', 'SyncConnectionChanged', 'SyncError'],
		(event) => {
			// The daemon reports every open library, and this shows the current one.
			const [{ library_id }] = Object.values(event);
			if (library_id !== client.getCurrentLibraryId()) return;

			if ('SyncStateChanged' in event) {
				const currentState = stateFromText(event.SyncStateChanged.new_state);
				if (currentState) setState((prev) => ({ ...prev, currentState }));
			} else if ('SyncActivity' in event) {
				const { activity_type, peer_device_id, timestamp } = event.SyncActivity;
				const add = addActivity({
					timestamp,
					peerDeviceId: peer_device_id,
					...describeActivity(activity_type),
				});
				setState((prev) => ({ ...prev, ...add(prev) }));
			} else if ('SyncConnectionChanged' in event) {
				const { peer_device_id, peer_name, connected, timestamp } = event.SyncConnectionChanged;
				const add = addActivity({
					timestamp,
					eventType: 'connection',
					peerDeviceId: peer_device_id,
					description: i18n.t(connected ? 'dialogs:sync.peerConnected' : 'dialogs:sync.peerDisconnected', { name: peer_name }),
				});
				setState((prev) => {
					const peers = prev.peers.map((p) =>
						p.deviceId === peer_device_id ? { ...p, isOnline: connected } : p
					);
					return { ...prev, ...add(prev), peers, hasActivity: peers.some((p) => p.isOnline) };
				});
			} else {
				const { message, peer_device_id, timestamp } = event.SyncError;
				const add = addActivity({
					timestamp,
					eventType: 'error',
					peerDeviceId: peer_device_id ?? undefined,
					description: message,
				});
				setState((prev) => ({ ...prev, ...add(prev), errorCount: prev.errorCount + 1 }));
			}
		}
	);

	return state;
}

const STATES: readonly SyncState[] = ['Uninitialized', 'Backfilling', 'CatchingUp', 'Ready', 'Paused'];

/** The event has the state as debug text, such as `Backfilling { peer: …, progress: 0 }`. */
function stateFromText(text: string): SyncState | undefined {
	return STATES.find((state) => state === /^\w+/.exec(text)?.[0]);
}

function describeActivity(activity: SyncActivityType): Pick<SyncActivity, 'eventType' | 'description'> {
	switch (activity.type) {
		case 'BroadcastSent':
			return { eventType: 'broadcast', description: i18n.t('dialogs:sync.broadcastChanges', { count: activity.data.changes }) };
		case 'ChangesReceived':
			return { eventType: 'received', description: i18n.t('dialogs:sync.receivedChanges', { count: activity.data.changes }) };
		case 'ChangesApplied':
			return { eventType: 'applied', description: i18n.t('dialogs:sync.appliedChanges', { count: activity.data.changes }) };
		case 'BackfillStarted':
			return { eventType: 'backfill', description: i18n.t('dialogs:sync.backfillStarted') };
		case 'BackfillCompleted':
			return { eventType: 'backfill', description: i18n.t('dialogs:sync.backfillCompleted', { count: activity.data.records }) };
		case 'CatchUpStarted':
			return { eventType: 'backfill', description: i18n.t('dialogs:sync.catchUpStarted') };
		case 'CatchUpCompleted':
			return { eventType: 'backfill', description: i18n.t('dialogs:sync.catchUpCompleted') };
	}
}
