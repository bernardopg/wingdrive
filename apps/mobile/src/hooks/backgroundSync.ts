import type { BackgroundSyncState, CoreModule } from "wing-mobile-core";

export type BackgroundSyncHint = "stopped" | "battery" | "notifications";

/**
 * What the user still has to allow for background sync to hold (MOB-021). Battery
 * optimization lets some phones stop the service; without notifications Android hides
 * the notice that the app is running. "stopped" means the choice is on but Android
 * refused the service, so nothing syncs in the background. Nothing to show while
 * background sync is off.
 */
export function backgroundSyncHints(state: BackgroundSyncState): BackgroundSyncHint[] {
	if (!state.supported || !state.enabled) return [];
	const hints: BackgroundSyncHint[] = [];
	// Right after the switch the service is still starting: only a refusal counts.
	if (!state.running && state.lastError) hints.push("stopped");
	if (!state.unrestrictedBattery) hints.push("battery");
	if (!state.notificationsAllowed) hints.push("notifications");
	return hints;
}

/** Android 13 (API 33) made the notification permission a runtime prompt. */
export function needsNotificationPrompt(platform: string, apiLevel: number | string): boolean {
	return platform === "android" && Number(apiLevel) >= 33;
}

export async function updateBackgroundSync(
	enabled: boolean,
	platform: string,
	apiLevel: number | string,
	core: Pick<CoreModule, "setBackgroundSync" | "getBackgroundSync">,
	requestNotifications: () => Promise<unknown>,
): Promise<BackgroundSyncState> {
	if (enabled && needsNotificationPrompt(platform, apiLevel)) {
		// Android runs the service even when it hides the notification.
		await requestNotifications();
	}
	const accepted = core.setBackgroundSync(enabled);
	const state = core.getBackgroundSync();
	if (enabled && !accepted) throw new BackgroundSyncRefused(state);
	return state;
}

/** Android did not start the service. Carries the state to show: the switch is off again. */
export class BackgroundSyncRefused extends Error {
	constructor(readonly state: BackgroundSyncState) {
		super(state.lastError || "Android did not start the background service");
		this.name = "BackgroundSyncRefused";
	}
}
