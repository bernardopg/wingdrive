import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import { LANGUAGE_CHOICE_KEY } from "../i18n/language";

import { asyncStorage, setStorageAvailable, storage } from "./__fixtures__/asyncStorage";

mock.module("@react-native-async-storage/async-storage", () => ({ default: asyncStorage }));

const { usePreferencesStore } = await import("./preferences");
const { useSidebarStore } = await import("./sidebar");
const {
	default: i18n,
	applyLanguage,
	applyStartupLanguage,
	chooseLanguage,
	loadLanguageChoice,
	systemLocale,
} = await import("../i18n");

beforeEach(async () => {
	setStorageAvailable(true);
	usePreferencesStore.setState(usePreferencesStore.getInitialState(), true);
	useSidebarStore.setState(useSidebarStore.getInitialState(), true);
	storage.clear();
	await i18n.changeLanguage("en");
});

afterEach(() => setStorageAvailable(true));

describe("persisted explorer preferences", () => {
	test("merges partial options for the same folder and leaves other folders at their defaults", () => {
		const actions = usePreferencesStore.getState();
		const defaults = { viewMode: "grid", gridSize: 120, showHiddenFiles: false } as const;
		expect(actions.getViewPreferences("/camera")).toEqual(defaults);
		actions.setViewPreferences("/camera", { viewMode: "list" });
		actions.setViewPreferences("/camera", { showHiddenFiles: true });

		expect(actions.getViewPreferences("/camera")).toEqual({
			viewMode: "list",
			gridSize: 120,
			showHiddenFiles: true,
		});
		expect(actions.getViewPreferences("/downloads")).toEqual(defaults);
	});

	test("rehydrates settings and view preferences after restarting", async () => {
		const actions = usePreferencesStore.getState();
		actions.setThemeMode("system");
		actions.setHapticsEnabled(false);
		actions.setHasCompletedOnboarding(true);
		actions.setAutoSwitchOnSync(false);
		actions.setViewPreferences("/camera", { gridSize: 180 });

		const snapshot = storage.get("wingdrive-preferences");
		expect(snapshot).toBeDefined();
		usePreferencesStore.setState(usePreferencesStore.getInitialState(), true);
		storage.set("wingdrive-preferences", snapshot!);
		await usePreferencesStore.persist.rehydrate();

		const restored = usePreferencesStore.getState();
		expect(restored).toMatchObject({
			themeMode: "system",
			hapticsEnabled: false,
			hasCompletedOnboarding: true,
			autoSwitchOnSync: false,
		});
		expect(restored.getViewPreferences("/camera")).toEqual({
			viewMode: "grid",
			gridSize: 180,
			showHiddenFiles: false,
		});
		await usePreferencesStore.persist.clearStorage();
		expect(storage.has("wingdrive-preferences")).toBe(false);
	});
});

describe("persisted sidebar", () => {
	test("restores the selected library and collapsed groups with the drawer closed", async () => {
		const actions = useSidebarStore.getState();
		expect(actions.isGroupCollapsed("devices")).toBe(false);
		actions.toggleGroup("devices");
		actions.toggleGroup("storage");
		actions.toggleGroup("devices");
		actions.setCurrentLibrary("photos");
		actions.setDrawerOpen(true);

		const snapshot = storage.get("wingdrive-sidebar");
		expect(snapshot).toBeDefined();
		useSidebarStore.setState(useSidebarStore.getInitialState(), true);
		storage.set("wingdrive-sidebar", snapshot!);
		await useSidebarStore.persist.rehydrate();

		const restored = useSidebarStore.getState();
		expect(restored.currentLibraryId).toBe("photos");
		expect(restored.isGroupCollapsed("storage")).toBe(true);
		expect(restored.isGroupCollapsed("devices")).toBe(false);
		expect(restored.isDrawerOpen).toBe(false);
		await useSidebarStore.persist.clearStorage();
		expect(storage.has("wingdrive-sidebar")).toBe(false);
	});
});

describe("mobile language choice", () => {
	test("restores a saved UI language ahead of a legacy core preference", async () => {
		expect(await chooseLanguage("en")).toBe("en");
		expect(storage.get(LANGUAGE_CHOICE_KEY)).toBe("en");
		applyLanguage("pt");
		expect(i18n.t("Today")).toBe("Hoje");
		expect(await applyStartupLanguage("pt")).toBe("en");
		expect(i18n.t("Today")).toBe("Today");
	});

	test("ignores an invalid stored choice and preserves legacy Portuguese", async () => {
		storage.set(LANGUAGE_CHOICE_KEY, "fr");
		expect(await loadLanguageChoice()).toBeNull();
		expect(await applyStartupLanguage("pt")).toBe("pt");
		expect(i18n.t("Today")).toBe("Hoje");
	});

	test("persists the system choice and resolves the language from the device locale", async () => {
		const expected = /^pt(?:-|$)/i.test(systemLocale() ?? "") ? "pt" : "en";
		expect(await chooseLanguage("system")).toBe(expected);
		expect(storage.get(LANGUAGE_CHOICE_KEY)).toBe("system");
		expect(await applyStartupLanguage("pt")).toBe(expected);
		expect(i18n.language).toBe(expected);
	});

	test("still applies a language for this session if reading or writing storage fails", async () => {
		setStorageAvailable(false);
		expect(await loadLanguageChoice()).toBeNull();
		expect(await chooseLanguage("pt")).toBe("pt");
		expect(i18n.t("Today")).toBe("Hoje");
		expect(storage.has(LANGUAGE_CHOICE_KEY)).toBe(false);
	});
});
