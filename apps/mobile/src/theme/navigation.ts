import { DarkTheme, type Theme } from "expo-router";
import { colors } from "./colors";

/** What the navigators draw behind and around the screens, for example during a transition. */
export const navigationTheme: Theme = {
	...DarkTheme,
	colors: {
		primary: colors.link,
		background: colors.app.DEFAULT,
		card: colors.sidebar.DEFAULT,
		text: colors.ink.DEFAULT,
		border: colors.app.line,
		notification: colors.accent.DEFAULT,
	},
};
