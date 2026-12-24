import type {WingdropOutgoing} from '@wingdrive/ts-client';
import {useEffect, useState} from 'react';

import {useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';

/**
 * Drops this device receives: the ones that wait for an answer or arrive, then the last ones that
 * ended. The prompt, the Wingdrop window and the settings all read this list, so an answer given in
 * one of them, or on another client, shows in every one. `poll` reads it without events.
 */
export function useIncomingDrops({poll = false}: {poll?: boolean} = {}) {
	const query = useCoreQuery(
		{type: 'network.wingdrop.incoming', input: null},
		{
			retry: false,
			refetchOnWindowFocus: 'always',
			// State changes are announced, bytes are read.
			refetchInterval: (query) =>
				query.state.data?.some((drop) => drop.state === 'receiving') ? 1000 : poll ? 5000 : false
		}
	);
	useEvent(['WingdropOffered', 'WingdropUpdated'], () => void query.refetch());
	return query;
}

/** Drops this device sends, then the last ones that ended. A daemon before 3.18 has no such list. */
export function useOutgoingDrops({enabled = true}: {enabled?: boolean} = {}) {
	const query = useCoreQuery(
		{type: 'network.wingdrop.outgoing', input: null},
		{
			enabled,
			retry: false,
			// State changes are announced, bytes are read.
			refetchInterval: (query) =>
				query.state.data?.some((drop) => drop.state === 'sending') ? 1000 : false
		}
	);
	useEvent('WingdropSendUpdated', () => void (enabled && query.refetch()));
	return query;
}

/** How far a drop is, from 0 to 1. */
export function sentFraction(drop: WingdropOutgoing): number {
	const total = Number(drop.total_bytes);
	return total > 0 ? Math.min(1, Number(drop.sent_bytes) / total) : 0;
}

/** Minutes and seconds until `until`, as "4:05", or null without a deadline. */
export function useTimeLeft(until: string | null | undefined): string | null {
	const [now, setNow] = useState(Date.now);
	useEffect(() => {
		if (!until) return;
		setNow(Date.now());
		const timer = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(timer);
	}, [until]);
	if (!until) return null;
	const seconds = Math.max(0, Math.ceil((Date.parse(until) - now) / 1000));
	return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, '0')}`;
}
