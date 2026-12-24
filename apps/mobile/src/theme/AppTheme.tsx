import { ThemeProvider } from "expo-router";
import { StatusBar } from "expo-status-bar";
import { VariableContextProvider } from "nativewind";
import { createContext, useContext, useEffect, useMemo, type ReactNode } from "react";
import { Appearance, useColorScheme } from "react-native";
import { useCoreQuery } from "../client";
import { navigationTheme } from "./navigation";
import { DEFAULT_THEME, paletteOf, type Palette } from "./palette";
import { useThemeStore } from "./themeStore";

const PaletteContext = createContext<Palette>(paletteOf(DEFAULT_THEME, [], "dark"));

/**
 * The theme colors for props that take a color and not a class: icons, spinners, placeholders, native views.
 * Use a class such as `text-ink-dull` everywhere else. docs/react/ui/colors.mdx says when to use each token.
 */
export const useColors = () => useContext(PaletteContext).colors;

/** Whether the theme is dark or light, for native views that draw their own background. */
export const useScheme = () => useContext(PaletteContext).scheme;

/** Draws the app in the chosen theme. A change reaches every mounted screen, without a restart. */
export function AppTheme({ children }: { children: ReactNode }) {
	const { theme, customThemes } = useThemeStore();
	const system = useColorScheme() === "light" ? "light" : "dark";
	const palette = useMemo(() => paletteOf(theme, customThemes, system), [theme, customThemes, system]);
	const navigation = useMemo(() => navigationTheme(palette), [palette]);

	// System bars, alerts and the keyboard. With "system" the phone decides again.
	const wanted = theme === "system" ? "unspecified" : palette.scheme;
	useEffect(() => Appearance.setColorScheme(wanted), [wanted]);

	return (
		<PaletteContext value={palette}>
			<VariableContextProvider value={palette.variables}>
				<StatusBar style={palette.scheme === "dark" ? "light" : "dark"} />
				<ThemeProvider value={navigation}>{children}</ThemeProvider>
			</VariableContextProvider>
		</PaletteContext>
	);
}

/** Takes the theme from the core as soon as it answers, and again after each change. */
export function CoreTheme() {
	const { data } = useCoreQuery("config.app.get", null);
	const preferences = data?.preferences;
	useEffect(() => {
		if (preferences) useThemeStore.setState({ theme: preferences.theme, customThemes: preferences.custom_themes });
	}, [preferences]);
	return null;
}
