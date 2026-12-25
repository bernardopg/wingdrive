import AsyncStorage from "@react-native-async-storage/async-storage";
import type { CustomTheme } from "@wingdrive/ts-client";
import { create } from "zustand";
import { createJSONStorage, persist } from "zustand/middleware";
import { DEFAULT_THEME } from "./palette";

interface ThemeStore {
	theme: string;
	customThemes: CustomTheme[];
	/** Whether the theme in the core is a choice for this phone. See `CoreTheme`. */
	adopted: boolean;
}

/**
 * The last theme that the core reported. The core owns the choice, but it starts after the first screen, so the app
 * keeps a copy to draw that screen in the right colors.
 */
export const useThemeStore = create<ThemeStore>()(
	persist((): ThemeStore => ({ theme: DEFAULT_THEME, customThemes: [], adopted: false }), {
		name: "wingdrive-theme",
		storage: createJSONStorage(() => AsyncStorage),
	})
);
