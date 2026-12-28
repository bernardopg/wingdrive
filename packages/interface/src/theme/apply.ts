import type { CustomTheme } from "@wingdrive/ts-client";
import type { CSSProperties } from "react";
import { isDarkColor } from "./derive";
import { DEFAULT_THEME, THEME_CLASSES, resolveTheme } from "./themes";
import { cssVariable, THEME_TOKENS, type ThemeColors, type ThemeToken } from "./tokens";

const CUSTOM_PREFIX = "custom:";

export const customPreference = (id: string) => `${CUSTOM_PREFIX}${id}`;

/** The custom theme that a preference selects, if it still exists. */
export function findCustom(preference: string, themes: readonly CustomTheme[] = []) {
	return themes.find((theme) => customPreference(theme.id) === preference);
}

const known = (colors: Record<string, string>) =>
	Object.entries(colors).filter(([token]) => (THEME_TOKENS as readonly string[]).includes(token)) as [ThemeToken, string][];

/**
 * The `color-scheme` of a custom theme with its own background. The browser draws scrollbars and native controls
 * in it. A built-in theme sets it in its style sheet, which a custom one on the same background inherits.
 */
const colorScheme = ({ app }: ThemeColors) => app && (isDarkColor(app) ? "dark" : "light");

/** Inline variables that draw a subtree in these colors, over the class of its base theme. */
export const themeStyle = (colors: ThemeColors) => {
	const scheme = colorScheme(colors);
	return {
		...Object.fromEntries(known(colors).map(([token, value]) => [cssVariable(token), value])),
		...(scheme && { colorScheme: scheme }),
	} as CSSProperties;
};

/** Class that scopes a subtree to the colors of a built-in theme, for previews. */
export function themePreviewClass(theme: string) {
	return THEME_CLASSES[resolveTheme(theme)] || "dark-theme";
}

/** Draws the window in a theme. An unknown one, such as a deleted custom theme, gives WingDrive Dark. */
export function applyTheme(preference: string, themes: readonly CustomTheme[] = []) {
	const custom = findCustom(preference, themes);
	const { classList, style } = document.documentElement;
	const next = THEME_CLASSES[resolveTheme(custom?.base ?? preference)] ?? THEME_CLASSES[DEFAULT_THEME];
	classList.remove(...Object.values(THEME_CLASSES).filter((name) => name && name !== next));
	if (next) classList.add(next);
	const colors = new Map(known(custom?.colors ?? {}));
	for (const token of THEME_TOKENS) {
		const value = colors.get(token);
		if (value) style.setProperty(cssVariable(token), value);
		else style.removeProperty(cssVariable(token));
	}
	const scheme = colorScheme(custom?.colors ?? {});
	if (scheme) style.setProperty("color-scheme", scheme);
	else style.removeProperty("color-scheme");
}

/** The colors that a theme gives to an element: `<html>` for the active one, or a preview. */
export function readColors(element: Element): ThemeColors {
	const computed = getComputedStyle(element);
	return Object.fromEntries(
		THEME_TOKENS.flatMap((token) => {
			const value = computed.getPropertyValue(cssVariable(token)).trim();
			return value ? [[token, value]] : [];
		})
	);
}
