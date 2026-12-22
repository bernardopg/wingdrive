import {create} from 'zustand';
import {persist} from 'zustand/middleware';

/**
 * # Side panel widths
 *
 * The sidebar and the Inspector keep the width you give them, on this device. The saved
 * value is a preference: `fitPanelWidths` decides what a window has room for, so a width
 * chosen on a large window comes back when the window grows again.
 */
export type SidePanel = 'sidebar' | 'inspector';

interface PanelLimits {
	min: number;
	max: number;
	default: number;
}

export const PANEL_LIMITS: Record<SidePanel, PanelLimits> = {
	sidebar: {min: 184, max: 420, default: 220},
	inspector: {min: 240, max: 560, default: 280}
};

/** Room the folder view keeps between the panels. */
export const MIN_CONTENT_WIDTH = 360;

export interface PanelWidths {
	sidebar: number;
	inspector: number;
}

function clamp(value: number, min: number, max: number) {
	return Math.round(Math.min(Math.max(value, min), max));
}

/** A saved or dragged width inside the panel's own limits; anything else is the default. */
function validWidth(panel: SidePanel, width: unknown): number {
	const limits = PANEL_LIMITS[panel];
	return typeof width === 'number' && Number.isFinite(width)
		? clamp(width, limits.min, limits.max)
		: limits.default;
}

/**
 * Widest `panel` may be when `available` pixels also hold the content and `reserved` pixels
 * of the other panel. A window too narrow for that still allows the default width.
 */
export function maxPanelWidth(panel: SidePanel, available: number, reserved: number): number {
	const limits = PANEL_LIMITS[panel];
	return clamp(available - reserved - MIN_CONTENT_WIDTH, limits.default, limits.max);
}

export interface PanelFit {
	/** Width to draw; 0 for a hidden panel. */
	widths: PanelWidths;
	/** Widest each panel can be made now. */
	max: PanelWidths;
}

/**
 * Fits the preferred widths into a window. The sidebar comes first and leaves the
 * Inspector its default width; the Inspector takes what is left.
 */
export function fitPanelWidths(
	preferred: PanelWidths,
	visible: Record<SidePanel, boolean>,
	available: number
): PanelFit {
	const maxSidebar = maxPanelWidth(
		'sidebar',
		available,
		visible.inspector ? PANEL_LIMITS.inspector.default : 0
	);
	const sidebar = visible.sidebar ? Math.min(validWidth('sidebar', preferred.sidebar), maxSidebar) : 0;
	const maxInspector = maxPanelWidth('inspector', available, sidebar);
	const inspector = visible.inspector
		? Math.min(validWidth('inspector', preferred.inspector), maxInspector)
		: 0;
	return {widths: {sidebar, inspector}, max: {sidebar: maxSidebar, inspector: maxInspector}};
}

interface PanelWidthsStore {
	widths: PanelWidths;
	setWidth(panel: SidePanel, width: number): void;
}

const DEFAULT_WIDTHS: PanelWidths = {
	sidebar: PANEL_LIMITS.sidebar.default,
	inspector: PANEL_LIMITS.inspector.default
};

export const usePanelWidthsStore = create<PanelWidthsStore>()(
	persist(
		(set) => ({
			widths: DEFAULT_WIDTHS,
			setWidth: (panel, width) =>
				set((state) => ({widths: {...state.widths, [panel]: validWidth(panel, width)}}))
		}),
		{
			name: 'wingdrive-panel-widths',
			version: 1,
			partialize: ({widths}) => ({widths}),
			merge: (saved, current) => {
				const widths = (saved as {widths?: Partial<PanelWidths>} | undefined)?.widths;
				return {
					...current,
					widths: {
						sidebar: validWidth('sidebar', widths?.sidebar),
						inspector: validWidth('inspector', widths?.inspector)
					}
				};
			}
		}
	)
);
