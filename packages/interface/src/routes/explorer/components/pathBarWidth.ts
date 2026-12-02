/**
 * Widths of the path bar pill in its states.
 *
 * The pill sits on the left of the top bar, whose items always stay visible. A folder with a
 * long name used to make the collapsed pill as wide as the name, which pushed the top bar past
 * the edge of a window about 1100 px wide. The collapsed pill now stops at
 * `COLLAPSED_MAX_WIDTH` and the name ends with an ellipsis; hovering shows the full path.
 */

/** Widest the collapsed pill gets, in pixels. */
export const COLLAPSED_MAX_WIDTH = 280;
/** Widest the expanded pill (breadcrumbs, URI or edit field) gets, in pixels. */
export const EXPANDED_MAX_WIDTH = 600;
/** Space for the device icon and the padding. */
const BASE_WIDTH = 70;

/** Width of the collapsed pill showing `name`. */
export function collapsedPathBarWidth(name: string): number {
	return Math.min(name.length * 8.5 + BASE_WIDTH, COLLAPSED_MAX_WIDTH);
}

/** Width of the expanded pill showing the breadcrumbs `names`. */
export function breadcrumbsPathBarWidth(names: string[]): number {
	const text = names.reduce((sum, name) => sum + name.length * 6.5, 0);
	const separators = Math.max(0, names.length - 1) * 16;
	return Math.min(text + separators + BASE_WIDTH, EXPANDED_MAX_WIDTH);
}

/** Width of the pill showing `text` in a text field (the URI or the edit field). */
export function textPathBarWidth(text: string, minWidth = 0): number {
	return Math.max(minWidth, Math.min(text.length * 7 + BASE_WIDTH, EXPANDED_MAX_WIDTH));
}
