import type { ThemeBase } from "@wingdrive/ts-client";
import { parseColor, toHex } from "./color";
import { isIconToken, ORIGINAL_ART, THEME_TOKENS, type ThemeColors } from "./tokens";

const FORMAT = "wingdrive-theme";
const VERSION = 1;
/** A theme has about 2 KB. */
const MAX_BYTES = 16 * 1024;
/** The core refuses a longer name (core/src/config/theme.rs). */
export const MAX_NAME = 60;

export interface ThemeDraft {
	name: string;
	base: ThemeBase;
	colors: ThemeColors;
}

export type ThemeFileError = "size" | "format" | "version" | "name" | "color";
export type ThemeFileResult = { theme: ThemeDraft } | { error: ThemeFileError };

export const writeThemeFile = ({ name, base, colors }: ThemeDraft) =>
	`${JSON.stringify({ format: FORMAT, version: VERSION, name, base, colors }, null, "\t")}\n`;

export const themeFileName = (name: string) =>
	`${name.normalize("NFKD").replace(/[^\w]+/g, "-").replace(/^-+|-+$/g, "").toLowerCase() || "theme"}.wingtheme.json`;

const isRecord = (value: unknown): value is Record<string, unknown> =>
	typeof value === "object" && value !== null && !Array.isArray(value);

/** Reads a theme that somebody shared. Nothing in it is trusted: only known colors in a known form pass. */
export function readThemeFile(text: string): ThemeFileResult {
	if (new Blob([text]).size > MAX_BYTES) return { error: "size" };
	let file: unknown;
	try {
		file = JSON.parse(text);
	} catch {
		return { error: "format" };
	}
	if (!isRecord(file) || file.format !== FORMAT || !isRecord(file.colors)) return { error: "format" };
	if (file.version !== VERSION) return { error: "version" };
	const { name, base } = file;
	if (base !== "dark" && base !== "light") return { error: "format" };
	if (typeof name !== "string" || !name.trim() || [...name.trim()].length > MAX_NAME || /[\u0000-\u001f\u007f]/.test(name)) {
		return { error: "name" };
	}
	const colors: ThemeColors = {};
	for (const [key, value] of Object.entries(file.colors)) {
		const token = THEME_TOKENS.find((known) => known === key);
		if (!token || typeof value !== "string") return { error: "color" };
		const rgb = parseColor(value);
		if (rgb) colors[token] = toHex(rgb);
		else if (value === ORIGINAL_ART && isIconToken(token)) colors[token] = value;
		else return { error: "color" };
	}
	return { theme: { name: name.trim(), base, colors } };
}
