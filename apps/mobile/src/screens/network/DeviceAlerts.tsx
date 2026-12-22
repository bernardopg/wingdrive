import { Pressable, Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { StatusIndicator } from "../../components/StatusIndicator";
import type { DeviceAlert } from "./peerStatus";

export interface AlertAction {
	label: string;
	onPress: () => void;
}

/** What needs attention on a device, each with the action that solves or dismisses it. */
export function DeviceAlerts({
	alerts,
	actionFor,
}: {
	alerts: readonly DeviceAlert[];
	/** `label` must already be translated */
	actionFor?: (alert: DeviceAlert) => AlertAction | undefined;
}) {
	const { t } = useTranslation("common");
	return alerts.map((alert) => {
		const action = actionFor?.(alert);
		const message = t(alert.key, { ...alert.values });
		return (
			<View key={alert.id} className="flex-row items-center gap-3 py-2">
				<View className="flex-1">
					<StatusIndicator severity={alert.severity} label={message} size={18} />
					{alert.detail && <Text className="text-ink-dull text-sm mt-1">{alert.detail}</Text>}
				</View>
				{action && (
					<Pressable
						accessibilityRole="button"
						accessibilityLabel={`${action.label}: ${message}`}
						onPress={action.onPress}
						className="min-h-[48px] min-w-[48px] items-center justify-center px-2"
					>
						<Text className="text-accent font-medium">{action.label}</Text>
					</Pressable>
				)}
			</View>
		);
	});
}

/** Actions for the alerts of this phone. */
export function phoneAlertAction(
	alert: DeviceAlert,
	t: (key: string) => string,
	{ openStorageSettings, restartBackgroundSync }: { openStorageSettings: () => void; restartBackgroundSync: () => void },
): AlertAction | undefined {
	if (alert.id === "background") return { label: t("Restart"), onPress: restartBackgroundSync };
	if (alert.id === "storage-access") return { label: t("Open settings"), onPress: openStorageSettings };
	return undefined;
}
