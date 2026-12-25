import type { AppConfigOutput, CustomTheme, SaveThemeInput, UpdateAppConfigInput } from "@wingdrive/ts-client";
import { findCustom } from "./apply";

type Preferences = Pick<AppConfigOutput["preferences"], "theme" | "language" | "custom_themes">;

/** The look that desktops share. With `custom`, `theme` is the built-in theme it starts from. */
export interface Appearance {
	theme: string;
	language: string;
	custom?: CustomTheme | null;
}

/** What this device shares. An older version reads only the built-in theme. */
export function toAppearance({ theme, language, custom_themes }: Preferences): Appearance {
	const custom = findCustom(theme, custom_themes);
	return custom ? { theme: custom.base, language, custom } : { theme, language };
}

const sameColors = (a: CustomTheme["colors"], b: CustomTheme["colors"]) =>
	Object.keys(a).length === Object.keys(b).length && Object.entries(a).every(([token, value]) => b[token] === value);

const sameCustom = (a: CustomTheme | null | undefined, b: CustomTheme | null | undefined) =>
	a && b ? a.id === b.id && a.name === b.name && a.base === b.base && sameColors(a.colors, b.colors) : !a && !b;

export const sameAppearance = (a: Appearance, b: Appearance) =>
	a.theme === b.theme && a.language === b.language && sameCustom(a.custom, b.custom);

/** Shows on this device what another one shared. A custom theme keeps its id, so later changes to it arrive too. */
export async function takeAppearance(
	{ theme, language, custom }: Appearance,
	local: Appearance,
	saveTheme: (input: SaveThemeInput) => Promise<unknown>,
	update: (input: UpdateAppConfigInput) => Promise<{ success: boolean }>
) {
	if (!custom) return (await update({ theme, language })).success;
	if (!sameCustom(custom, local.custom)) {
		const { id, name, base, colors } = custom;
		await saveTheme({ id, name, base, colors, activate: true, received: true });
	}
	return language === local.language || (await update({ language })).success;
}
