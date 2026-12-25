import type { CustomTheme } from "@wingdrive/ts-client";
import dark from "@wingdrive/tokens/raw-colors";
import light from "@wingdrive/tokens/raw-colors-light";
import { isDarkColor } from "../../../../packages/interface/src/theme/derive";

/** `colors.app.darkBox` is the color of `bg-app-dark-box`. */
export type Colors = typeof dark;
export type Scheme = "dark" | "light";
type Nested = { readonly [name: string]: string | Nested };

export interface Palette {
	/** The keyboard, the system bars and the glass follow it. */
	scheme: Scheme;
	colors: Colors;
	/** The colors for the classes: `tailwind.config.js` maps `bg-app` to `var(--wing-app)`. */
	variables: Record<`--${string}`, string>;
}

/** The themes that ship with the phone apps. `system` is one of the other two. */
export const PHONE_THEMES = ["dark", "light", "system"] as const;
export const DEFAULT_THEME = "dark";

const kebab = (name: string) => name.replace(/[A-Z]/g, "-$&").toLowerCase();
const tokenOf = (prefix: string, key: string) => (key === "DEFAULT" ? prefix : `${prefix && `${prefix}-`}${kebab(key)}`);

/** `{ app: { DEFAULT, darkBox } }` as `{ "app": …, "app-dark-box": … }`, the names of the desktop tokens. */
export const flatten = (colors: Nested, prefix = ""): Record<string, string> =>
	Object.fromEntries(
		Object.entries(colors).flatMap(([key, value]) => {
			const token = tokenOf(prefix, key);
			return typeof value === "string" ? [[token, value]] : Object.entries(flatten(value, token));
		})
	);

/** The colors with those of a custom theme in place. A value that is not a color, such as `original`, is left out. */
const withCustom = <T extends Nested>(colors: T, custom: Record<string, string>, prefix = ""): T =>
	Object.fromEntries(
		Object.entries(colors).map(([key, value]) => {
			const token = tokenOf(prefix, key);
			if (typeof value !== "string") return [key, withCustom(value, custom, token)];
			return [key, custom[token]?.startsWith("#") ? custom[token] : value];
		})
	) as T;

export const customPreference = (id: string) => `custom:${id}`;

/** The colors of a theme. An unknown one, such as a deleted custom theme, gives WingDrive Dark. */
export function paletteOf(preference: string, customThemes: readonly CustomTheme[], system: Scheme): Palette {
	const custom = customThemes.find((theme) => customPreference(theme.id) === preference);
	const base = custom?.base ?? (preference === "system" ? system : preference);
	const colors = withCustom(base === "light" ? light : dark, custom?.colors ?? {});
	return {
		scheme: isDarkColor(colors.app.DEFAULT) ? "dark" : "light",
		colors,
		variables: Object.fromEntries(Object.entries(flatten(colors)).map(([token, value]) => [`--wing-${token}`, value])),
	};
}
