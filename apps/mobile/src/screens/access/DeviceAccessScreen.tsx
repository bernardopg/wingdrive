import { ActivityIndicator, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { AccessProblem } from "../../components/access/AccessProblem";
import { DeviceChoice } from "../../components/access/DeviceChoice";
import { useDevicesAccess } from "../../components/access/useAccess";
import { ScreenHeader } from "../../components/ScreenHeader";
import { useColors } from "../../theme/AppTheme";

/** Changes what one paired device may see. */
export function DeviceAccessScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const { id } = useLocalSearchParams<{ id: string }>();
	const { data, error, refetch } = useDevicesAccess();
	const access = data?.find((device) => device.device_id === id);
	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/network"));

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top, paddingBottom: insets.bottom }}>
			<ScreenHeader title={access?.device_name ?? t("Device")} onBack={goBack} />
			<View className="flex-1 px-4 pt-4 pb-3">
				{access ? (
					<DeviceChoice access={access} onClose={goBack} />
				) : error ? (
					<AccessProblem error={error} onRetry={() => void refetch()} />
				) : data ? (
					<Text className="text-ink-dull py-6 text-center">{t("This device is no longer paired")}</Text>
				) : (
					<ActivityIndicator size="large" color={colors.link} />
				)}
			</View>
		</View>
	);
}
