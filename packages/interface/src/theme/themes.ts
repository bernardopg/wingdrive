/** What a new profile opens with, and what a profile with an unknown theme falls back to. */
export const DEFAULT_THEME = "dark";

/** The built-in themes in the order Settings shows them. The core accepts the same ids (core/src/config/theme.rs). */
export const THEME_GROUPS = [
	{ id: "wingdrive", themes: ["dark", "light", "system"] },
	{
		id: "more",
		themes: ["classic-dark", "classic-light", "midnight", "noir", "slate", "nord", "mocha"],
	},
	{ id: "t3", themes: ["t3-code", "t3-chat", "grove", "ocean", "ember", "iris"] },
	{
		id: "community",
		themes: ["catppuccin", "gruvbox", "solarized", "rose-pine", "dracula", "tokyo-night"],
	},
] as const;

export const BUILT_IN_THEMES: readonly string[] = THEME_GROUPS.flatMap((group) => [...group.themes]);

/** Themes that follow the light or dark setting of the system. */
export const ADAPTIVE_THEMES: ReadonlySet<string> = new Set([
	"system", "t3-code", "t3-chat", "grove", "ocean", "ember", "iris", "catppuccin", "gruvbox",
	"solarized", "rose-pine",
]);

/** The class on `<html>` for each theme. WingDrive Dark is the default and has none. */
export const THEME_CLASSES: Readonly<Record<string, string>> = {
	...Object.fromEntries(BUILT_IN_THEMES.filter((id) => id !== "system").map((id) => [id, `${id}-theme`])),
	dark: "",
	light: "vanilla-theme",
};

export function resolveTheme(theme: string) {
	if (theme !== "system") return theme;
	if (typeof window === "undefined") return DEFAULT_THEME;
	return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}
