/** Every color a theme can set, in the order the editor shows them. The CSS variable is `--color-<token>`. */
export const TOKEN_GROUPS = [
	{ id: "text", tokens: ["ink", "ink-dull", "ink-faint", "link"] },
	{ id: "accent", tokens: ["accent", "accent-faint", "accent-deep", "accent-ink"] },
	{ id: "symbols", tokens: ["symbol", "symbol-active", "sidebar-symbol"] },
	{ id: "icons", tokens: ["icon-folder", "icon-file", "icon-device"] },
	{
		id: "app",
		tokens: [
			"app", "app-box", "app-dark-box", "app-darker-box", "app-light-box", "app-overlay",
			"app-input", "app-focus", "app-line", "app-divider", "app-button", "app-hover",
			"app-selected", "app-selected-item", "app-active", "app-frame", "app-slider",
			"app-explorer-scrollbar", "app-shade",
		],
	},
	{
		id: "sidebar",
		tokens: [
			"sidebar", "sidebar-box", "sidebar-line", "sidebar-ink", "sidebar-ink-dull",
			"sidebar-ink-faint", "sidebar-divider", "sidebar-button", "sidebar-selected", "sidebar-shade",
		],
	},
	{
		id: "menu",
		tokens: ["menu", "menu-line", "menu-ink", "menu-faint", "menu-hover", "menu-selected", "menu-shade"],
	},
	{ id: "status", tokens: ["status-success", "status-warning", "status-error", "status-info"] },
] as const;

export type TokenGroupId = (typeof TOKEN_GROUPS)[number]["id"];
export type ThemeToken = (typeof TOKEN_GROUPS)[number]["tokens"][number];
export type ThemeColors = Partial<Record<ThemeToken, string>>;

export const THEME_TOKENS: readonly ThemeToken[] = TOKEN_GROUPS.flatMap((group) => [...group.tokens]);

/** Icon images are recolored with these. `original` keeps the art as drawn. */
export const ICON_TOKENS = ["icon-folder", "icon-file", "icon-device"] as const;
export type IconToken = (typeof ICON_TOKENS)[number];
export const ORIGINAL_ART = "original";

export const cssVariable = (token: ThemeToken) => `--color-${token}`;
export const isIconToken = (token: string): token is IconToken =>
	(ICON_TOKENS as readonly string[]).includes(token);
