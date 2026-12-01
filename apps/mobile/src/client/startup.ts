import AsyncStorage from "@react-native-async-storage/async-storage";
import type { AppConfigOutput, LibraryInfo } from "@wingdrive/ts-client/generated/types";
import { applyStartupLanguage } from "../i18n";
import { usePreferencesStore } from "../stores/preferences";
import { useSidebarStore } from "../stores/sidebar";
import type { WingDriveClient } from "./WingDriveClient";

async function readStoredLibraryId(): Promise<string | null> {
	const data = await AsyncStorage.getItem("wingdrive-sidebar");
	if (!data) return null;
	try {
		const parsed = JSON.parse(data);
		return typeof parsed?.state?.currentLibraryId === "string" ? parsed.state.currentLibraryId : null;
	} catch {
		return null;
	}
}

export async function initializeMobileClient(client: WingDriveClient, deviceName: string) {
	await client.initialize(deviceName);

	try {
		const config = await client.coreQuery<AppConfigOutput>("config.app.get", null);
		await applyStartupLanguage(config?.preferences?.language);
	} catch {
		await applyStartupLanguage(null);
	}

	try {
		const storedLibraryId = await readStoredLibraryId();
		const libraries = await client.coreQuery<LibraryInfo[]>("libraries.list", { include_stats: false });
		if (Array.isArray(libraries) && libraries.length > 0) {
			const storedLibrary = libraries.find((library) => library.id === storedLibraryId);
			if (storedLibrary) {
				client.setCurrentLibrary(storedLibrary.id);
			} else {
				const firstLibrary = libraries[0];
				client.setCurrentLibrary(firstLibrary.id);
				await AsyncStorage.setItem("wingdrive-sidebar", JSON.stringify({
					state: { currentLibraryId: firstLibrary.id, collapsedGroups: [] },
				}));
			}
		} else {
			console.warn("[WingDriveProvider] No libraries available to auto-select");
		}
	} catch (error) {
		console.error("[WingDriveProvider] Failed to restore the current library:", error);
	}

	return client.subscribe((event) => {
		if (typeof event !== "object" || !("LibraryCreated" in event)) return;
		const { id, source } = event.LibraryCreated;
		if (source === "Sync" && usePreferencesStore.getState().autoSwitchOnSync) {
			client.setCurrentLibrary(id);
			useSidebarStore.getState().setCurrentLibrary(id);
		}
	});
}
