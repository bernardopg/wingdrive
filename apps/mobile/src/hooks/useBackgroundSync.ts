import { useCallback, useEffect, useRef, useState } from "react";
import { AppState, Linking, PermissionsAndroid, Platform } from "react-native";
import { WingMobileCore } from "wing-mobile-core";
import { BackgroundSyncRefused, updateBackgroundSync } from "./backgroundSync";

/** How long the service takes to enter the foreground and report it. */
export const SERVICE_SETTLE_MS = 1500;

/**
 * Background sync on Android (MOB-021): a foreground service keeps the core syncing with
 * paired devices while the app is closed. Read again when the app returns to the
 * foreground, since battery and notification grants happen in system settings.
 */
export function useBackgroundSync() {
	const [state, setState] = useState(() => WingMobileCore.getBackgroundSync());
	const refresh = useCallback(() => setState(WingMobileCore.getBackgroundSync()), []);

	useEffect(() => {
		const subscription = AppState.addEventListener("change", (next) => {
			if (next === "active") refresh();
		});
		return () => subscription.remove();
	}, [refresh]);

	// The service reports that it runs, or why it could not, a moment after the switch.
	const settleTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
	useEffect(() => () => clearTimeout(settleTimer.current), []);

	const setEnabled = useCallback(
		async (enabled: boolean) => {
			clearTimeout(settleTimer.current);
			try {
				const next = await updateBackgroundSync(
					enabled,
					Platform.OS,
					Platform.Version,
					WingMobileCore,
					() => PermissionsAndroid.request(PermissionsAndroid.PERMISSIONS.POST_NOTIFICATIONS),
				);
				setState(next);
				if (enabled) settleTimer.current = setTimeout(refresh, SERVICE_SETTLE_MS);
			} catch (error) {
				// The switch shows what Android kept, not what was asked.
				if (error instanceof BackgroundSyncRefused) setState(error.state);
				throw error;
			}
		},
		[refresh],
	);

	const allowUnrestrictedBattery = useCallback(() => {
		WingMobileCore.openBatteryOptimizationSettings();
	}, []);

	const allowNotifications = useCallback(() => {
		void Linking.openSettings();
	}, []);

	return { state, setEnabled, allowUnrestrictedBattery, allowNotifications };
}
