import { useLayoutEffect, type RefObject } from "react";

/** What a source screen showed when a person left it by opening a related item. */
export interface SourceView {
	/** Words in the search field, also those not yet in the URL. */
	query: string;
	/** Scroll position of the item list. */
	listTop: number;
	/** Scroll position of the open item. */
	panelTop: number;
	/** Pages a person asked for in each group of related items, by the group's key. */
	pages: Record<string, number>;
}

/** Views kept at once; older ones open at the top again. */
const MAX_VIEWS = 100;

// Keyed by history entry and outside the component, so a view outlives the screen when the person
// switches tabs before going back.
const views = new Map<string, SourceView>();

export function saveSourceView(locationKey: string, view: SourceView): void {
	views.delete(locationKey);
	views.set(locationKey, view);
	const oldest = views.keys().next().value;
	if (views.size > MAX_VIEWS && oldest !== undefined) views.delete(oldest);
}

/** The view a person left at this history entry, or `undefined` when they did not leave it that way. */
export function savedSourceView(locationKey: string): SourceView | undefined {
	return views.get(locationKey);
}

const TAKES_OVER = ["wheel", "touchstart", "pointerdown", "keydown"] as const;

/**
 * Puts a scroll container back at `top`. Its content may still be loading, so the position is set
 * again each time the first child grows, until it is reached or the person scrolls.
 */
export function useRestoredScroll(
	ref: RefObject<HTMLElement | null>,
	top: number | undefined,
	/** Changes when another view is restored or the container appears. */
	restoreKey: string,
): void {
	useLayoutEffect(() => {
		const element = ref.current;
		const content = element?.firstElementChild;
		if (!element || !content || top === undefined) return;
		const stop = () => {
			observer.disconnect();
			for (const event of TAKES_OVER) element.removeEventListener(event, stop);
		};
		const restore = () => {
			element.scrollTop = top;
			if (Math.abs(element.scrollTop - top) <= 1) stop();
		};
		const observer = new ResizeObserver(restore);
		observer.observe(content);
		for (const event of TAKES_OVER) element.addEventListener(event, stop, { passive: true });
		restore();
		return stop;
	}, [ref, top, restoreKey]);
}
