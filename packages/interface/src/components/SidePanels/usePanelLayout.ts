import {createContext, useContext, useLayoutEffect, useMemo, useState, type RefObject} from 'react';

import {fitPanelWidths, usePanelWidthsStore, type PanelWidths, type SidePanel} from '../../stores/panelWidths';

export interface DrawnPanelWidths extends PanelWidths {
	/** Whether an edge is being dragged, when nothing should animate behind the pointer. */
	resizing: boolean;
}

/** Widths the shell draws its side panels with; 0 for a hidden panel. */
export const PanelWidthsContext = createContext<DrawnPanelWidths>({sidebar: 0, inspector: 0, resizing: false});

export function usePanelWidths(): DrawnPanelWidths {
	return useContext(PanelWidthsContext);
}

function useWidth(ref: RefObject<HTMLElement | null>): number {
	const [width, setWidth] = useState(() => window.innerWidth);
	useLayoutEffect(() => {
		const element = ref.current;
		if (!element) return;
		const update = () => setWidth(element.clientWidth || window.innerWidth);
		update();
		const observer = new ResizeObserver(update);
		observer.observe(element);
		return () => observer.disconnect();
	}, [ref]);
	return width;
}

export interface PanelLayout {
	drawn: DrawnPanelWidths;
	/** Widest each panel can be made now. */
	max: PanelWidths;
	/** Follows the pointer during a drag; null draws the saved width again. */
	drag(panel: SidePanel, width: number | null): void;
	/** Saves the width. */
	resize(panel: SidePanel, width: number): void;
}

/**
 * Widths of the side panels inside `shell`. A pane of the split view measures itself, so
 * each half keeps room for its own content.
 */
export function usePanelLayout(
	shell: RefObject<HTMLElement | null>,
	sidebarVisible: boolean,
	inspectorVisible: boolean
): PanelLayout {
	const available = useWidth(shell);
	const saved = usePanelWidthsStore((state) => state.widths);
	const resize = usePanelWidthsStore((state) => state.setWidth);
	const [dragged, setDragged] = useState<{panel: SidePanel; width: number} | null>(null);

	const layout = useMemo(() => {
		const {widths, max} = fitPanelWidths(
			dragged ? {...saved, [dragged.panel]: dragged.width} : saved,
			{sidebar: sidebarVisible, inspector: inspectorVisible},
			available
		);
		return {drawn: {...widths, resizing: dragged !== null}, max};
	}, [saved, dragged, sidebarVisible, inspectorVisible, available]);
	return {
		...layout,
		drag: (panel, width) => setDragged(width === null ? null : {panel, width}),
		resize
	};
}
