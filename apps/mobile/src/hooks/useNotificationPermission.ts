import { useCallback, useEffect, useState } from "react";
import { AppState, PermissionsAndroid, Platform } from "react-native";
import { WingMobileCore } from "wing-mobile-core";
import { requestNotifications } from "./notifications";

export function askForNotifications(): Promise<boolean> {
	return requestNotifications(Platform.OS, Platform.Version, WingMobileCore, () =>
		PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.POST_NOTIFICATIONS),
	);
}

/**
 * Whether the system lets WingDrive notify; null until it is known. Read again when the app
 * returns to the front, since the person changes it in the system settings.
 */
export function useNotificationPermission() {
	const [allowed, setAllowed] = useState<boolean | null>(null);
	const refresh = useCallback(() => {
		void WingMobileCore.notificationsAllowed().then(setAllowed, () => setAllowed(false));
	}, []);

	useEffect(() => {
		refresh();
		const subscription = AppState.addEventListener("change", (next) => {
			if (next === "active") refresh();
		});
		return () => subscription.remove();
	}, [refresh]);

	const request = useCallback(async () => {
		const granted = await askForNotifications();
		setAllowed(granted);
		return granted;
	}, []);

	return { allowed, request };
}
