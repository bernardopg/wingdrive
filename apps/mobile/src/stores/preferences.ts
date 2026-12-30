import { create } from "zustand";
import { persist, createJSONStorage } from "zustand/middleware";
import { asyncStorageAdapter } from "./storage";

interface ViewPreferences {
	viewMode: "grid" | "list" | "media";
	gridSize: number;
	showHiddenFiles: boolean;
}

interface PreferencesStore {
	// Haptics
	hapticsEnabled: boolean;
	setHapticsEnabled: (enabled: boolean) => void;

	// View preferences per location/path
	viewPreferences: Record<string, ViewPreferences>;
	getViewPreferences: (key: string) => ViewPreferences;
	setViewPreferences: (key: string, prefs: Partial<ViewPreferences>) => void;

	// Onboarding
	hasCompletedOnboarding: boolean;
	setHasCompletedOnboarding: (completed: boolean) => void;

	// Sync preferences
	autoSwitchOnSync: boolean;
	setAutoSwitchOnSync: (enabled: boolean) => void;
}

const defaultViewPreferences: ViewPreferences = {
	viewMode: "grid",
	gridSize: 120,
	showHiddenFiles: false,
};

export const usePreferencesStore = create<PreferencesStore>()(
	persist(
		(set, get) => ({
			// Haptics
			hapticsEnabled: true,
			setHapticsEnabled: (enabled) => set({ hapticsEnabled: enabled }),

			// View preferences
			viewPreferences: {},
			getViewPreferences: (key) => {
				return get().viewPreferences[key] ?? defaultViewPreferences;
			},
			setViewPreferences: (key, prefs) =>
				set((state) => ({
					viewPreferences: {
						...state.viewPreferences,
						[key]: {
							...(state.viewPreferences[key] ??
								defaultViewPreferences),
							...prefs,
						},
					},
				})),

			// Onboarding
			hasCompletedOnboarding: false,
			setHasCompletedOnboarding: (completed) =>
				set({ hasCompletedOnboarding: completed }),

			// Sync preferences
			autoSwitchOnSync: true,
			setAutoSwitchOnSync: (enabled) => set({ autoSwitchOnSync: enabled }),
		}),
		{
			name: "wingdrive-preferences",
			storage: createJSONStorage(() => asyncStorageAdapter),
		},
	),
);
