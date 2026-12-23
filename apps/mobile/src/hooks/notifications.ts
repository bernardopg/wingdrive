import type { CoreModule } from "wing-mobile-core";
import { needsNotificationPrompt } from "./backgroundSync";

/** Set once the app asked for the notification permission by itself, so it never nags. */
export const NOTIFICATIONS_ASKED_KEY = "wingdrive.notifications.asked";

/**
 * Asks the system to let WingDrive notify, and says whether it may. Both systems ask only once:
 * after a refusal the answer comes back at once and only the system settings can change it.
 */
export async function requestNotifications(
	platform: string,
	apiLevel: number | string,
	core: Pick<CoreModule, "requestNotifications">,
	askAndroid: () => Promise<unknown>,
): Promise<boolean> {
	if (needsNotificationPrompt(platform, apiLevel)) await askAndroid();
	return core.requestNotifications();
}
