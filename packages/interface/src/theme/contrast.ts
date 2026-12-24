import { contrastRatio, readableOn } from "./color";
import type { ThemeColors, ThemeToken } from "./tokens";

/** WCAG 2.2 AA for text, and for symbols and other graphics. */
export const TEXT_MIN = 4.5;
export const GRAPHIC_MIN = 3;

export interface ContrastRule {
	color: ThemeToken;
	on: readonly ThemeToken[];
	min: number;
}

/** The pairs that the interface draws. Every built-in theme passes all of them, checked in themes.test.ts. */
export const CONTRAST_RULES: readonly ContrastRule[] = [
	{
		color: "ink",
		on: [
			"app", "app-box", "app-dark-box", "app-darker-box", "app-overlay", "app-input", "app-button",
			"app-hover", "app-selected", "app-selected-item",
		],
		min: TEXT_MIN,
	},
	{
		color: "ink-dull",
		on: ["app", "app-box", "app-dark-box", "app-overlay", "app-input", "app-button", "app-hover", "app-selected"],
		min: TEXT_MIN,
	},
	{ color: "ink-faint", on: ["app", "app-box", "app-dark-box", "app-overlay", "app-input"], min: TEXT_MIN },
	{ color: "link", on: ["app", "app-box", "app-overlay"], min: TEXT_MIN },
	{ color: "accent-ink", on: ["accent"], min: TEXT_MIN },
	{ color: "accent-ink", on: ["accent-faint", "accent-deep"], min: GRAPHIC_MIN },
	{ color: "symbol", on: ["app", "app-box"], min: GRAPHIC_MIN },
	{ color: "symbol-active", on: ["app", "app-box", "app-selected"], min: GRAPHIC_MIN },
	{ color: "sidebar-ink", on: ["sidebar", "sidebar-box", "sidebar-button", "sidebar-selected"], min: TEXT_MIN },
	{ color: "sidebar-ink-dull", on: ["sidebar", "sidebar-box", "sidebar-selected"], min: TEXT_MIN },
	{ color: "sidebar-ink-faint", on: ["sidebar"], min: TEXT_MIN },
	{ color: "sidebar-symbol", on: ["sidebar", "sidebar-selected"], min: GRAPHIC_MIN },
	{ color: "menu-ink", on: ["menu", "menu-hover", "menu-selected"], min: TEXT_MIN },
	{ color: "menu-faint", on: ["menu"], min: TEXT_MIN },
	{ color: "status-success", on: ["app", "app-box"], min: TEXT_MIN },
	{ color: "status-warning", on: ["app", "app-box"], min: TEXT_MIN },
	{ color: "status-error", on: ["app", "app-box"], min: TEXT_MIN },
	{ color: "status-info", on: ["app", "app-box"], min: TEXT_MIN },
];

export interface ContrastResult {
	color: ThemeToken;
	on: ThemeToken;
	min: number;
	ratio: number;
	passes: boolean;
}

/** Measures every pair whose two colors are known. */
export function measureContrast(colors: ThemeColors): ContrastResult[] {
	return CONTRAST_RULES.flatMap(({ color, on, min }) =>
		on.flatMap((background) => {
			const ratio = contrastRatio(colors[color] ?? "", colors[background] ?? "");
			return ratio === null ? [] : [{ color, on: background, min, ratio, passes: ratio >= min }];
		})
	);
}

/** A color for `token` that passes all its pairs, as close as possible to the current one. Null if none does. */
export function fixContrast(colors: ThemeColors, token: ThemeToken): string | null {
	const limits = CONTRAST_RULES.filter((rule) => rule.color === token).flatMap(({ on, min }) =>
		on.flatMap((background) => {
			const value = colors[background];
			return value ? [{ background: value, min }] : [];
		})
	);
	return readableOn(colors[token] ?? "", limits);
}
