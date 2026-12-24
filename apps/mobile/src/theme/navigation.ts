import { DarkTheme, DefaultTheme, type Theme } from "expo-router";
import type { Palette } from "./palette";

/** What the navigators draw behind and around the screens, for example during a transition. */
export const navigationTheme = ({ scheme, colors }: Palette): Theme => ({
	...(scheme === "dark" ? DarkTheme : DefaultTheme),
	colors: {
		primary: colors.link,
		background: colors.app.DEFAULT,
		card: colors.sidebar.DEFAULT,
		text: colors.ink.DEFAULT,
		border: colors.app.line,
		notification: colors.accent.DEFAULT,
	},
});
