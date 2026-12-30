import {dialogManager} from '@wingdrive/primitives';
import {useEffect, useSyncExternalStore} from 'react';

/**
 * Which questions were shown by themselves, and whether one may be shown now.
 *
 * A question interrupts once. After that it waits behind its entry in the sidebar. The IDs of a
 * library and a device stay the same after a restart, so those are remembered; a question of
 * another device gets a new ID when that device asks again.
 */
const STORE = 'wingdrive-access-seen';
const isLasting = (id: string) => /^(?:setup|device):/.test(id);

function stored(): string[] {
	try {
		const ids: unknown = JSON.parse(localStorage.getItem(STORE) ?? '[]');
		return Array.isArray(ids) ? ids.filter((id) => typeof id === 'string') : [];
	} catch {
		return [];
	}
}

const now = new Set<string>();

export const seenQuestions = {
	/** Reads the storage each time: another window can have shown the question. */
	has: (id: string) => now.has(id) || (isLasting(id) && stored().includes(id)),
	add: (...ids: string[]) => {
		for (const id of ids) now.add(id);
		const lasting = ids.filter(isLasting);
		if (lasting.length === 0) return;
		try {
			localStorage.setItem(STORE, JSON.stringify([...new Set([...stored(), ...lasting])]));
		} catch {
			// Then the question comes once per start.
		}
	},
	/** For tests: as after the first start. */
	reset: () => {
		now.clear();
		try {
			localStorage.removeItem(STORE);
		} catch {
			// Nothing was stored.
		}
	}
};

let holders = 0;
const listeners = new Set<() => void>();
const notify = () => listeners.forEach((listener) => listener());

/** Keeps questions back while `active`, for a dialog that the dialog manager does not know. */
export function useHoldQuestions(active: boolean) {
	useEffect(() => {
		if (!active) return;
		holders++;
		notify();
		return () => {
			holders--;
			notify();
		};
	}, [active]);
}

const subscribe = (listener: () => void) => {
	listeners.add(listener);
	const stop = dialogManager.subscribeGlobal(listener);
	return () => {
		listeners.delete(listener);
		stop();
	};
};
const isBusy = () => holders > 0 || dialogManager.getComponents().length > 0;

/** Whether the person is in a dialog, which a question would cover. */
export function useIsInDialog(): boolean {
	return useSyncExternalStore(subscribe, isBusy, isBusy);
}
