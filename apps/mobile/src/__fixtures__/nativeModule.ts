/// <reference types="bun" />

import { beforeEach, mock } from "bun:test";
import type { BackgroundSyncState, CoreModule } from "wing-mobile-core";

export const backgroundState: BackgroundSyncState = {
	supported: true,
	enabled: false,
	running: false,
	unrestrictedBattery: true,
	notificationsAllowed: true,
};

export const nativeModule = {
	initialize: mock<CoreModule["initialize"]>(async () => 0),
	sendMessage: mock<CoreModule["sendMessage"]>(),
	addListener: mock<CoreModule["addListener"]>(() => () => {}),
	shutdown: mock<CoreModule["shutdown"]>(),
	canOpenFiles: true,
	hasAllFilesAccess: mock(() => true),
	openAllFilesAccessSettings: mock(() => true),
	openFile: mock<CoreModule["openFile"]>(() => true),
	shareFile: mock<CoreModule["shareFile"]>(() => true),
	getBackgroundSync: mock<CoreModule["getBackgroundSync"]>(() => backgroundState),
	setBackgroundSync: mock<CoreModule["setBackgroundSync"]>((enabled) => enabled),
	openBatteryOptimizationSettings: mock(() => true),
	notificationsAllowed: mock<CoreModule["notificationsAllowed"]>(async () => true),
	requestNotifications: mock<CoreModule["requestNotifications"]>(async () => true),
	showNotification: mock<CoreModule["showNotification"]>(async () => true),
};

// The real module loads the native Expo runtime on import.
mock.module("wing-mobile-core", () => ({ WingMobileCore: nativeModule }));

export function registerNativeModule() {
	beforeEach(() => {
		nativeModule.initialize.mockReset().mockResolvedValue(0);
		nativeModule.sendMessage.mockReset();
		nativeModule.addListener.mockReset().mockImplementation(() => () => {});
		nativeModule.shutdown.mockReset();
		nativeModule.hasAllFilesAccess.mockReset().mockReturnValue(true);
		nativeModule.openAllFilesAccessSettings.mockClear();
		nativeModule.openFile.mockReset().mockReturnValue(true);
		nativeModule.shareFile.mockReset().mockReturnValue(true);
		nativeModule.getBackgroundSync.mockReset().mockReturnValue(backgroundState);
		nativeModule.setBackgroundSync.mockClear();
		nativeModule.openBatteryOptimizationSettings.mockClear();
		nativeModule.notificationsAllowed.mockReset().mockResolvedValue(true);
		nativeModule.requestNotifications.mockReset().mockResolvedValue(true);
		nativeModule.showNotification.mockReset().mockResolvedValue(true);
	});
}
