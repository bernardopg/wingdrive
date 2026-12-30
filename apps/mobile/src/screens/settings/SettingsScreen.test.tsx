import { act } from "react";
import { afterEach, describe, expect, mock, spyOn, test } from "bun:test";
import type { DeviceInfo, LibraryInfo } from "@wingdrive/ts-client";
import type { LibraryAccess } from "@wingdrive/ts-client/generated/types";
import { alert, changeAppState, openSettings, permission, removeAppStateListener, router, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, mutate, queries, refetch, removeLibraryListener, setCurrentLibrary, settleAction } from "../../__fixtures__/screenClient";
import { backgroundState, nativeModule } from "../../__fixtures__/nativeModule";
import { libraryAccess, phone, wantsToManage } from "../../__fixtures__/access";
import { asyncStorage, storage } from "../../stores/__fixtures__/asyncStorage";
import { AppResetContext } from "../../contexts";
import { LANGUAGE_CHOICE_KEY } from "../../i18n/language";
import { usePreferencesStore } from "../../stores/preferences";

registerScreenTest();

const { SettingsScreen } = await import("./SettingsScreen");
const resetApp = mock(() => {});
const library = { id: "receipts", name: "Receipts" } satisfies Partial<LibraryInfo>;
const device = { name: "Test phone", os: "Android", hardware_model: "Pixel" } satisfies Partial<DeviceInfo>;

function showSettings() {
	return screen.render(<AppResetContext.Provider value={{ resetApp }}><SettingsScreen /></AppResetContext.Provider>);
}

afterEach(() => {
	storage.clear();
	resetApp.mockClear();
	usePreferencesStore.getState().setAutoSwitchOnSync(false);
});

describe("Settings screen", () => {
	test("tracks the current library, renames the correct IDs and removes the listener", async () => {
		queries.set("core.status", { data: { device_info: device, version: "3.9.0" } });
		queries.set("libraries.info", { data: library });
		await showSettings();
		expect(screen.text()).not.toContain("Library name");
		await act(async () => setCurrentLibrary(library.id));
		expect(screen.text()).toContain("Receipts");
		expect(screen.text()).toContain("Android · Pixel");
		await screen.press("Device name");
		await screen.enter("", "  Travel phone  ");
		await screen.press("Save");
		expect(mutate).toHaveBeenLastCalledWith("device.update", { name: "Travel phone" }, expect.any(Object));
		await settleAction("device.update", {});
		expect(refetch).toHaveBeenCalledTimes(1);

		await screen.press("Library name");
		await screen.enter("", "Invoices");
		await screen.press("Save");
		expect(mutate).toHaveBeenLastCalledWith("libraries.rename", {
			library_id: library.id, new_name: "Invoices",
		}, expect.any(Object));
		await settleAction("libraries.rename", undefined, new Error("Name already taken"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Name already taken");
		await screen.unmount();
		expect(removeLibraryListener).toHaveBeenCalled();
	});

	test("leads to who may use the library, and says when it waits", async () => {
		setCurrentLibrary(library.id);
		queries.set("access.library", { data: libraryAccess("Receipts") });
		await showSettings();
		expect(screen.text()).toContain("Who may use this libraryWaiting for your answer");
		await screen.press("Who may use this library");
		expect(router.push).toHaveBeenCalledWith({ pathname: "/library-access", params: { id: "receipts" } });

		const states: [Partial<LibraryAccess>, string][] = [
			[{ devices: [phone()] }, "Only this phone has this library."],
			[{ manager_name: "Desk" }, "Waiting for Desk"],
			[{ manager_name: "" }, "Waiting for another device"],
			[{ manager_name: "Pocket", managed_here: true }, "This phone manages this library"],
			[{ manager_name: "Desk", devices: [phone({ role: "editor" })] }, "Desk manages this library"],
			[{ manager_name: "", devices: [phone({ role: "editor" })] }, "Another device manages this library"],
		];
		for (const [access, line] of states) {
			queries.set("access.library", { data: libraryAccess("Receipts", access) });
			await showSettings();
			expect(screen.text()).toContain(`Who may use this library${line}`);
		}
		// The manager changes, and this phone has not answered yet.
		queries.set("access.requests", { data: [wantsToManage("1", "Receipts", true)] });
		await showSettings();
		expect(screen.text()).toContain("Who may use this libraryWaiting for your answer");
	});

	test("discards a rename prompt when the selected library changes", async () => {
		setCurrentLibrary(library.id);
		queries.set("libraries.info", { data: library });
		await showSettings();
		await screen.press("Library name");
		await screen.enter("", "Old draft");
		queries.set("libraries.info", { data: { id: "other", name: "Other" } });
		await act(async () => setCurrentLibrary("other"));
		expect(document.querySelector('[role="dialog"]')).toBeNull();
		expect(mutate).not.toHaveBeenCalled();
	});

	test("sends toggles to their scope and stores and sends the language choice", async () => {
		setCurrentLibrary(library.id);
		await showSettings();
		await screen.toggle("Generate thumbnails");
		expect(mutate).toHaveBeenLastCalledWith("config.library.update", { generate_thumbnails: true }, expect.any(Object));
		await screen.toggle("Peer-to-peer networking");
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { networking_enabled: true }, expect.any(Object));
		await screen.press("Language");
		await screen.confirmAlert("Português");
		expect(storage.get(LANGUAGE_CHOICE_KEY)).toBe("pt");
		expect(screen.text()).toContain("Português");
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { language: "pt" }, expect.any(Object));
	});

	test("receiving with Wingdrop turns off at once", async () => {
		const wingdrop = { enabled: true, review_senders: false, effective_destination: "/data/app/Wingdrop" };
		queries.set("config.app.get", { data: { services: {}, preferences: {}, wingdrop } });
		await showSettings();
		expect(screen.text()).toContain("/data/app/Wingdrop");
		await screen.toggle("Receive files with Wingdrop");
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { wingdrop_enabled: false }, expect.any(Object));
	});

	test("saves received files in Downloads only with access to it, and only when asked", async () => {
		const wingdrop = { enabled: true, review_senders: false, destination: null, effective_destination: "/data/app/Wingdrop" };
		queries.set("config.app.get", { data: { services: {}, preferences: {}, wingdrop } });
		nativeModule.hasAllFilesAccess.mockReturnValue(false);
		await showSettings();
		await screen.toggle("Save in Downloads");
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Open settings");
		expect(nativeModule.openAllFilesAccessSettings).toHaveBeenCalledTimes(1);

		nativeModule.hasAllFilesAccess.mockReturnValue(true);
		await screen.toggle("Save in Downloads");
		const destination = "/storage/emulated/0/Download";
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { wingdrop_destination: destination }, expect.any(Object));
		queries.set("config.app.get", { data: { services: {}, preferences: {}, wingdrop: { ...wingdrop, destination } } });
		await showSettings();
		await screen.toggle("Save in Downloads");
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { wingdrop_destination: "" }, expect.any(Object));
	});

	test("confirms cache clearing and reports a failed core reset", async () => {
		await showSettings();
		await screen.press("Clear cache");
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Clear");
		expect(mutate).toHaveBeenLastCalledWith("core.ephemeral_reset", { confirm: true }, expect.any(Object));
		await settleAction("core.ephemeral_reset", undefined, new Error("Cache is busy"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Cache is busy");

		await screen.press("Reset All Data");
		await screen.confirmAlert("Reset");
		expect(mutate).toHaveBeenLastCalledWith("core.reset", { confirm: true }, expect.any(Object));
		await settleAction("core.reset", undefined, new Error("Core is busy"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Core is busy");
		expect(resetApp).not.toHaveBeenCalled();
		storage.set("preference", "old");
		await settleAction("core.reset", {});
		expect(storage.has("preference")).toBe(false);
		expect(resetApp).toHaveBeenCalledTimes(1);
	});

	test("restores the app after a successful core reset even if clearing preferences fails", async () => {
		const clear = spyOn(asyncStorage, "clear").mockRejectedValueOnce(new Error("Preferences are unavailable"));
		try {
			await showSettings();
			await screen.press("Reset All Data");
			await screen.confirmAlert("Reset");
			await settleAction("core.reset", {});
			expect(alert).toHaveBeenLastCalledWith("Error", "Preferences are unavailable");
			expect(resetApp).toHaveBeenCalledTimes(1);
		} finally {
			clear.mockRestore();
		}
	});

	test("reports a rejected Android notification permission request", async () => {
		permission.mockRejectedValueOnce(new Error("Permission request failed"));
		await showSettings();
		await screen.toggle("Keep running in the background");
		expect(alert).toHaveBeenLastCalledWith("Error", "Permission request failed");
		expect(nativeModule.setBackgroundSync).not.toHaveBeenCalled();
	});

	test("opens Android permission settings and removes the listener when leaving", async () => {
		nativeModule.getBackgroundSync.mockReturnValue({
			...backgroundState, enabled: true, unrestrictedBattery: false, notificationsAllowed: false,
		});
		await showSettings();
		await screen.press("Allow unrestricted battery use");
		expect(nativeModule.openBatteryOptimizationSettings).toHaveBeenCalledTimes(1);
		await screen.press("Allow notifications");
		expect(openSettings).toHaveBeenCalledTimes(1);
		await screen.toggle("Keep running in the background");
		expect(nativeModule.setBackgroundSync).toHaveBeenLastCalledWith(false);
		expect(permission).not.toHaveBeenCalled();
		nativeModule.getBackgroundSync.mockReturnValue(backgroundState);
		await changeAppState("active");
		expect(screen.text()).not.toContain("Allow notifications");
		await screen.unmount();
		expect(removeAppStateListener).toHaveBeenCalledTimes(1);
	});
});
