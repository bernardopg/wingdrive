import { contrastRatio, hslToRgb, mix, parseColor, rgbToHsl, luminance, toHex } from "./color";
import { CONTRAST_RULES, fixContrast, TEXT_MIN } from "./contrast";
import type { ThemeColors, ThemeToken } from "./tokens";

/** The few colors that give a whole theme. The editor shows them first and derives the others. */
export const MAIN_COLORS = [
	"app", "sidebar", "ink", "accent", "symbol", "icon-folder", "icon-file", "icon-device",
] as const satisfies readonly ThemeToken[];
export type MainColor = (typeof MAIN_COLORS)[number];

export const isDarkColor = (color: string) => luminance(parseColor(color) ?? [0, 0, 0]) < 0.18;

function shift(color: string, by: number): string {
	const rgb = parseColor(color);
	if (!rgb) return color;
	const [hue, saturation, lightness] = rgbToHsl(rgb);
	return toHex(hslToRgb([hue, saturation, Math.min(96, Math.max(4, lightness + by))]));
}

/** White or near black, whichever reads better on a filled button. White wins when both pass. */
export function inkOn(background: string): string {
	const white = contrastRatio("#ffffff", background) ?? 0;
	const black = contrastRatio("#0b0b10", background) ?? 0;
	return white >= TEXT_MIN || white >= black ? "#ffffff" : "#0b0b10";
}

/** Surfaces: how far each one goes from the background to the text, in dark and in light themes. */
const APP_STEPS: Partial<Record<ThemeToken, [dark: number, light: number]>> = {
	"app-box": [0.04, 0.025],
	"app-dark-box": [0.02, 0.035],
	"app-overlay": [0.03, 0],
	"app-input": [0.06, 0],
	"app-button": [0.08, 0.04],
	"app-hover": [0.06, 0.05],
	"app-line": [0.13, 0.12],
	"app-frame": [0.16, 0],
	"app-slider": [0.09, 0.1],
	"app-light-box": [0.24, 0],
	"app-explorer-scrollbar": [0.22, 0.25],
	menu: [0.015, 0],
	"menu-line": [0.12, 0.1],
};
const TINTED_STEPS: Partial<Record<ThemeToken, [dark: number, light: number]>> = {
	"app-selected-item": [0.12, 0.08],
	"app-selected": [0.22, 0.15],
	"app-active": [0.3, 0.22],
	"menu-hover": [0.22, 0.12],
	"menu-selected": [0.3, 0.18],
};
const SIDEBAR_STEPS: Partial<Record<ThemeToken, [dark: number, light: number]>> = {
	"sidebar-box": [0.06, 0],
	"sidebar-button": [0.08, 0],
	"sidebar-divider": [0.08, 0.06],
	"sidebar-line": [0.13, 0.12],
	"sidebar-shade": [0.13, 0],
};

function surfaces(steps: typeof APP_STEPS, background: string, toward: string): ThemeColors {
	const at = isDarkColor(background) ? 0 : 1;
	return Object.fromEntries(Object.entries(steps).map(([token, step]) => [token, mix(background, toward, step[at])]));
}

function fromApp(colors: ThemeColors, app: string): ThemeColors {
	const ink = colors.ink ?? "#ffffff";
	const accent = colors.accent ?? ink;
	const dark = isDarkColor(app);
	return {
		app,
		...surfaces(APP_STEPS, app, ink),
		...surfaces(TINTED_STEPS, app, accent),
		"app-darker-box": dark ? mix(app, "#000000", 0.2) : mix(app, ink, 0.05),
		"app-focus": dark ? mix(app, "#000000", 0.3) : mix(app, ink, 0.02),
		"app-divider": dark ? mix(app, "#000000", 0.55) : mix(app, ink, 0.18),
		"app-shade": dark ? "#000000" : mix(app, ink, 0.5),
		"menu-shade": "#000000",
	};
}

function fromSidebar(colors: ThemeColors, sidebar: string): ThemeColors {
	const ink = colors["sidebar-ink"] ?? colors.ink ?? "#ffffff";
	return {
		sidebar,
		...surfaces(SIDEBAR_STEPS, sidebar, ink),
		"sidebar-selected": mix(sidebar, colors.accent ?? ink, isDarkColor(sidebar) ? 0.24 : 0.16),
	};
}

function fromInk(colors: ThemeColors, ink: string): ThemeColors {
	const app = colors.app ?? "#000000";
	const sidebar = colors.sidebar ?? app;
	return {
		ink,
		"ink-dull": mix(ink, app, 0.25),
		"ink-faint": mix(ink, app, 0.42),
		"sidebar-ink": ink,
		"sidebar-ink-dull": mix(ink, sidebar, 0.25),
		"sidebar-ink-faint": mix(ink, sidebar, 0.42),
		"menu-ink": ink,
		"menu-faint": mix(ink, app, 0.2),
	};
}

const fromAccent = (accent: string): ThemeColors => ({
	accent,
	"accent-faint": shift(accent, 7),
	"accent-deep": shift(accent, -7),
	"accent-ink": inkOn(accent),
	link: accent,
	"symbol-active": accent,
});

/** Text and symbols that the person did not choose directly move until they can be read. */
function readable(colors: ThemeColors, chosen: ThemeToken): ThemeColors {
	const next = { ...colors };
	for (const token of new Set(CONTRAST_RULES.map((rule) => rule.color))) {
		if (token === chosen) continue;
		next[token] = fixContrast(next, token) ?? next[token];
	}
	return next;
}

/** The whole theme after one of its main colors changes. */
export function deriveTheme(colors: ThemeColors, main: MainColor, value: string): ThemeColors {
	const next: ThemeColors = { ...colors, [main]: value };
	switch (main) {
		case "app":
			Object.assign(next, fromApp(next, value));
			break;
		case "sidebar":
			Object.assign(next, fromSidebar(next, value));
			break;
		case "ink":
			Object.assign(next, fromInk(next, value));
			break;
		case "accent":
			Object.assign(next, fromAccent(value));
			Object.assign(next, surfaces(TINTED_STEPS, next.app ?? "#000000", value));
			next["sidebar-selected"] = fromSidebar(next, next.sidebar ?? "#000000")["sidebar-selected"];
			break;
		case "symbol":
			next["sidebar-symbol"] = value;
			break;
		default:
			// An icon color changes only its icons
			return next;
	}
	return readable(next, main);
}
