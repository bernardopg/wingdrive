import {createContext, useContext, useLayoutEffect, useMemo, useState, type RefObject} from 'react';

import {
	fitPanelWidths,
	usePanelWidthsStore,
	usePanePanels,
	type PanelWidths,
	type SidePanel
} from '../../stores/panelWidths';
import {usePane} from '../TabManager/PaneContext';

export interface DrawnPanelWidths extends PanelWidths {
	/** Whether an edge is being dragged, when nothing should animate behind the pointer. */
	resizing: boolean;
}

/** Widths the shell draws its side panels with; 0 for a hidden panel. */
export const PanelWidthsContext = createContext<DrawnPanelWidths>({sidebar: 0, inspector: 0, resizing: false});

export function usePanelWidths(): DrawnPanelWidths {
	return useContext(PanelWidthsContext);
}

/** Width of `ref`, or of the whole window for a pane of the split view. */
function useWidth(ref: RefObject<HTMLElement | null>, split: boolean): number {
	const [width, setWidth] = useState(() => window.innerWidth);
	useLayoutEffect(() => {
		const element = split ? document.documentElement : ref.current;
		if (!element) return;
		const update = () => setWidth(element.clientWidth || window.innerWidth);
		update();
		const observer = new ResizeObserver(update);
		observer.observe(element);
		return () => observer.disconnect();
	}, [ref, split]);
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
 * Widths of the side panels inside `shell`. The split view shows the sidebar in its first
 * pane and the Inspector in the second; both keep room for the content of the two panes.
 */
export function usePanelLayout(
	shell: RefObject<HTMLElement | null>,
	sidebarVisible: boolean,
	inspectorVisible: boolean
): PanelLayout {
	const {pane, split} = usePane();
	const available = useWidth(shell, split);
	const otherPanel = usePanePanels((state) => (split ? state[pane === 'primary' ? 'secondary' : 'primary'].width : 0));
	const setPanePanel = usePanePanels((state) => state.setPanel);
	const saved = usePanelWidthsStore((state) => state.widths);
	const resize = usePanelWidthsStore((state) => state.setWidth);
	const [dragged, setDragged] = useState<{panel: SidePanel; width: number} | null>(null);

	const layout = useMemo(() => {
		const preferred = dragged ? {...saved, [dragged.panel]: dragged.width} : saved;
		const {widths, max} =
			split && pane === 'secondary'
				? fitPanelWidths(
						{...preferred, sidebar: otherPanel},
						{sidebar: otherPanel > 0, inspector: inspectorVisible},
						available,
						2
					)
				: fitPanelWidths(
						preferred,
						{sidebar: sidebarVisible, inspector: split ? otherPanel > 0 : inspectorVisible},
						available,
						split ? 2 : 1
					);
		return {
			drawn: {
				sidebar: sidebarVisible ? widths.sidebar : 0,
				inspector: inspectorVisible ? widths.inspector : 0,
				resizing: dragged !== null
			},
			max
		};
	}, [saved, dragged, sidebarVisible, inspectorVisible, available, split, pane, otherPanel]);

	const {sidebar, inspector, resizing} = layout.drawn;
	useLayoutEffect(() => {
		setPanePanel(pane, {width: split ? sidebar + inspector : 0, resizing});
		return () => setPanePanel(pane, {width: 0, resizing: false});
	}, [pane, split, sidebar, inspector, resizing, setPanePanel]);

	return {
		...layout,
		drag: (panel, width) => setDragged(width === null ? null : {panel, width}),
		resize
	};
}
