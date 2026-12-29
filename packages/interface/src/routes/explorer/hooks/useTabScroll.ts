import { useLayoutEffect, useRef, type RefObject } from "react";
import { useExplorer } from "../context";

/** Nothing runs when the app is closed, so a position is also saved after the scroll rests this long. */
const SAVE_DELAY_MS = 400;

/**
 * Starts each visit to a folder where it was left, or at the top, and saves its position when the scroll
 * rests and when the visit ends.
 *
 * `ready` says that the element is tall enough to scroll there. A view can stay mounted while the folder
 * changes: `setScrollPosition` belongs to one visit, so a new one means that the visit changed.
 */
export function useTabScroll(ref: RefObject<HTMLDivElement | null>, ready: boolean) {
	const {scrollPosition, setScrollPosition} = useExplorer();
	const position = useRef(scrollPosition);
	const restored = useRef(false);

	useLayoutEffect(() => {
		const element = ref.current;
		if (!element) return;
		position.current = scrollPosition;
		restored.current = false;
		// The next folder can already be in the element when this visit ends, and a shorter one cuts
		// `scrollTop`. So the position comes from the last scroll event.
		let timer: ReturnType<typeof setTimeout> | undefined;
		const onScroll = () => {
			if (!restored.current) return;
			position.current = {top: element.scrollTop, left: element.scrollLeft};
			clearTimeout(timer);
			timer = setTimeout(() => setScrollPosition(position.current), SAVE_DELAY_MS);
		};
		element.addEventListener("scroll", onScroll, {passive: true});
		return () => {
			element.removeEventListener("scroll", onScroll);
			clearTimeout(timer);
			setScrollPosition(position.current);
		};
		// Only a new visit reads `scrollPosition`; saving one must not start it again.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, [ref, setScrollPosition]);

	useLayoutEffect(() => {
		if (!ready || restored.current) return;
		restored.current = true;
		ref.current?.scrollTo(position.current.left, position.current.top);
	}, [ready, ref, setScrollPosition]);
}
