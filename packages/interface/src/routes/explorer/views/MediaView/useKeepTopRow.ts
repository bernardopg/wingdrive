import {useLayoutEffect, useRef, type RefObject} from 'react';

interface RowLayout {
	columns: number;
	/** Distance between the tops of two rows. */
	rowHeight: number;
	/** Height above the first row. */
	offset: number;
}

interface TopRow {
	/** First file of the row at the top of the view. */
	index: number;
	/** Part of that row already scrolled past, from 0 to 1. */
	progress: number;
}

export function topRowAt(scrollTop: number, {columns, rowHeight, offset}: RowLayout): TopRow | null {
	const position = (scrollTop - offset) / rowHeight;
	if (position < 0) return null;
	const row = Math.floor(position);
	return {index: row * columns, progress: position - row};
}

export function scrollTopFor({index, progress}: TopRow, {columns, rowHeight, offset}: RowLayout): number {
	return offset + (Math.floor(index / columns) + progress) * rowHeight;
}

interface Drawn extends RowLayout {
	scrollTop: number;
	viewHeight: number;
	/** Null at the very top, where there is nothing to keep. */
	topRow: TopRow | null;
}

/**
 * Keeps the same files at the top of the view when the column count or the row height changes.
 *
 * A resize passes through widths where the gallery is short and the browser cuts `scrollTop`, so
 * the position comes from the last scroll of the person and not from the element. `ready` says
 * that the element already has the height of `layout`.
 */
export function useKeepTopRow(ref: RefObject<HTMLElement | null>, layout: RowLayout, ready: boolean) {
	const {columns, rowHeight, offset} = layout;
	const drawn = useRef<Drawn | null>(null);

	useLayoutEffect(() => {
		const element = ref.current;
		if (!element || !ready) return;
		const previous = drawn.current;
		if (previous?.columns === columns && previous.rowHeight === rowHeight) return;
		const next = {columns, rowHeight, offset};
		const topRow = previous ? previous.topRow : topRowAt(element.scrollTop, next);
		if (topRow) element.scrollTop = scrollTopFor(topRow, next);
		drawn.current = {...next, topRow, scrollTop: element.scrollTop, viewHeight: element.clientHeight};
	}, [ref, columns, rowHeight, offset, ready]);

	useLayoutEffect(() => {
		const element = ref.current;
		if (!element || !ready) return;
		const onScroll = () => {
			const layout = drawn.current;
			if (!layout) return;
			const {scrollTop, clientHeight, scrollHeight} = element;
			// A taller view cuts the position too, before the new width is known.
			const cut =
				clientHeight > layout.viewHeight &&
				scrollTop < layout.scrollTop &&
				scrollTop >= scrollHeight - clientHeight - 1;
			layout.viewHeight = clientHeight;
			if (!cut && Math.abs(scrollTop - layout.scrollTop) < 1) return;
			layout.scrollTop = scrollTop;
			if (!cut) layout.topRow = topRowAt(scrollTop, layout);
		};
		element.addEventListener('scroll', onScroll, {passive: true});
		return () => element.removeEventListener('scroll', onScroll);
	}, [ref, ready]);
}
