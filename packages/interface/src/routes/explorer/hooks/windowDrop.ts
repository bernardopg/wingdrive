import {dropOperation, modifierKeysNow} from '../../../hooks/useModifierKeys';

type Offer = {id: string; library: string; operation: 'copy' | 'move'};
let current: BroadcastChannel | undefined;

// Only a currently dragging window can answer. Paths stay in memory for the drag.
export function offerDrop(
	paths: string[],
	library: () => string | null,
	refresh: () => void
) {
	if (typeof BroadcastChannel === 'undefined' || !library()) return;
	current?.close();
	const channel = new BroadcastChannel('wingdrive-drop');
	current = channel;
	const offer = {
		id: crypto.randomUUID(),
		library: library(),
		operation: dropOperation('copy', modifierKeysNow())
	};
	const timer = setTimeout(close, 120000);
	function close() {
		clearTimeout(timer);
		channel.close();
		if (current === channel) current = undefined;
	}
	let claimed = false;
	channel.onmessage = ({data}) => {
		if (
			data.kind === 'lookup' &&
			!claimed &&
			JSON.stringify(paths) === JSON.stringify(data.paths)
		) {
			claimed = true;
			channel.postMessage({reply: data.request, offer});
		}
		if (data.id !== offer.id || !claimed) return;
		if (data.kind === 'live' && library() === offer.library)
			channel.postMessage({reply: data.request, offer});
		if (data.kind === 'finished') {
			refresh();
			close();
		}
	};
	return close;
}

function ask(
	request: {kind: 'lookup'; paths: string[]} | {kind: 'live'; id: string}
) {
	return new Promise<Offer | null>((resolve) => {
		if (typeof BroadcastChannel === 'undefined') return resolve(null);
		const channel = new BroadcastChannel('wingdrive-drop');
		const id = crypto.randomUUID();
		const timer = setTimeout(() => finish(null), 350);
		function finish(value: Offer | null) {
			clearTimeout(timer);
			channel.close();
			resolve(value);
		}
		channel.onmessage = ({data}) => {
			if (data.reply === id) finish(data.offer);
		};
		channel.postMessage({...request, request: id});
	});
}
export const findDrop = (paths: string[]) => ask({kind: 'lookup', paths});
export async function canCommit(offer: Offer, library: string | null) {
	if (!library || offer.library !== library) return false;
	const active = await ask({kind: 'live', id: offer.id});
	return active?.id === offer.id && active.library === library;
}
export function finishDrop(id: string) {
	const channel = new BroadcastChannel('wingdrive-drop');
	channel.postMessage({kind: 'finished', id});
	channel.close();
}
