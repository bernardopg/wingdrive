/**
 * The desktop notification for `AdapterUpdatesAvailable`.
 *
 * The daemon announces each adapter version once (it remembers them across restarts), so the app
 * shows every event it receives. Updates that wait for consent say so; automatic installs are
 * listed apart.
 */
import type {AdapterUpdateNotice} from '@wingdrive/ts-client';

import type {DesktopNotificationRequest} from '../JobManager/jobNotification';

type Translate = (key: string, options?: Record<string, unknown>) => string;

export interface AdapterUpdatesEvent {
	updates: AdapterUpdateNotice[];
	installed: AdapterUpdateNotice[];
}

/** Reads the event payload, which arrives as `{AdapterUpdatesAvailable: {...}}`. */
export function adapterUpdatesFrom(event: unknown): AdapterUpdatesEvent | null {
	const payload = (event as {AdapterUpdatesAvailable?: Partial<AdapterUpdatesEvent>} | null)
		?.AdapterUpdatesAvailable;
	if (!payload) return null;
	return {updates: payload.updates ?? [], installed: payload.installed ?? []};
}

function names(items: AdapterUpdateNotice[]): string {
	return items.map((item) => `${item.name} ${item.available}`).join(', ');
}

/** The notification for one event, or null when it carries nothing to tell. */
export function buildAdapterUpdateNotification(
	event: AdapterUpdatesEvent,
	t: Translate
): DesktopNotificationRequest | null {
	const {updates, installed} = event;
	if (updates.length === 0 && installed.length === 0) return null;
	const lines: string[] = [];
	if (updates.length > 0) {
		lines.push(names(updates));
		if (updates.some((update) => update.security)) lines.push(t('adapterUpdates.security'));
		if (updates.some((update) => update.needs_consent)) lines.push(t('adapterUpdates.consent'));
	}
	if (installed.length > 0) {
		lines.push(t('adapterUpdates.installed', {names: names(installed)}));
	}
	return {
		title:
			updates.length > 0
				? t('adapterUpdates.title', {count: updates.length})
				: t('adapterUpdates.installedTitle', {count: installed.length}),
		body: lines.join('\n'),
		kind: 'info',
		openLabel: t('adapterUpdates.open')
	};
}
