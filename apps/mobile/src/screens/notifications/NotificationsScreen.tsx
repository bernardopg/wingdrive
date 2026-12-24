import { Alert, Linking, Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { ArrowLeft } from "phosphor-react-native";
import {
	NOTIFICATION_CATEGORIES,
	notificationSettings,
	type NotificationCategory,
	type UpdateAppConfigInput,
} from "@wingdrive/ts-client";
import { useCoreAction, useCoreQuery } from "../../client";
import { SettingsGroup, SettingsLink, SettingsList, SettingsRow, SettingsToggle, Switch } from "../../components/primitive";
import { useNotificationPermission } from "../../hooks/useNotificationPermission";
import { useColors } from "../../theme/AppTheme";

const CATEGORY_LABELS = {
	transfers: "Copy and move",
	deletions: "Delete",
	archives: "Compress and extract",
	undo: "Undo",
	wingdrop: "Wingdrop",
	indexing: "Indexing",
	previews: "Thumbnails and previews",
	cloud: "Cloud sync and Google Photos",
	sources: "Adapters",
	analysis: "Text recognition, transcripts, duplicates and search",
	other: "Extensions and downloads",
} satisfies Record<NotificationCategory, string>;

/** What this phone announces, in general and per kind of task. Paired devices keep their own choices. */
export function NotificationsScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const permission = useNotificationPermission();
	const appConfig = useCoreQuery("config.app.get", null);
	const updateApp = useCoreAction("config.app.update", { onSuccess: () => appConfig.refetch() });

	const loaded = !!appConfig.data;
	const settings = notificationSettings(appConfig.data?.notifications);
	const save = (input: UpdateAppConfigInput) =>
		updateApp.mutate(input, { onError: (error) => Alert.alert(t("Error"), error.message) });

	const allow = async () => {
		// The systems ask once. After a refusal only their settings change it.
		if (!(await permission.request())) await Linking.openSettings();
	};
	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/settings"));

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top }}>
			<View className="flex-row items-center gap-2 px-2 border-b border-app-line">
				<Pressable
					accessibilityRole="button"
					accessibilityLabel={t("Go back")}
					onPress={goBack}
					className="min-h-[48px] min-w-[48px] items-center justify-center"
				>
					<ArrowLeft size={22} color={colors.ink.DEFAULT} weight="bold" />
				</Pressable>
				<Text accessibilityRole="header" numberOfLines={1} className="flex-1 text-ink text-xl font-semibold">
					{t("Notifications")}
				</Text>
			</View>
			<SettingsList contentContainerStyle={{ paddingBottom: insets.bottom + 100 }}>
				<SettingsGroup>
					{[
						...(permission.allowed === false && settings.enabled
							? [
									<SettingsLink
										key="permission"
										label="Allow notifications"
										description="The system blocks notifications from WingDrive"
										onPress={() => void allow()}
									/>,
								]
							: []),
						<SettingsToggle
							key="enabled"
							label="Notifications"
							description="Tell you when a task ends or files arrive while WingDrive is not on screen"
							value={settings.enabled}
							disabled={!loaded}
							onValueChange={(value) => {
								save({ notifications_enabled: value });
								if (value) void permission.request();
							}}
						/>,
						<SettingsToggle
							key="sounds"
							label="Notification sounds"
							value={settings.sounds}
							disabled={!loaded || !settings.enabled}
							onValueChange={(value) => save({ notifications_sounds: value })}
						/>,
						<SettingsToggle
							key="focused"
							label="Notify while WingDrive is open"
							value={settings.while_focused}
							disabled={!loaded || !settings.enabled}
							onValueChange={(value) => save({ notifications_while_focused: value })}
						/>,
						<SettingsToggle
							key="automatic"
							label="Include automatic tasks"
							description="Also announce rescans, previews and scheduled syncs that WingDrive starts by itself"
							value={settings.automatic_jobs}
							disabled={!loaded || !settings.enabled}
							onValueChange={(value) => save({ notifications_automatic_jobs: value })}
						/>,
					]}
				</SettingsGroup>

				<SettingsGroup header="By kind of task">
					{NOTIFICATION_CATEGORIES.map((category) => {
						const label = CATEGORY_LABELS[category];
						const { notify, sound } = settings.categories[category];
						return (
							<SettingsRow
								key={category}
								label={label}
								trailing={
									<View className="flex-row gap-4">
										<View className="items-center gap-1">
											<Text className="text-ink-dull text-xs">{t("Notify")}</Text>
											<Switch
												accessibilityLabel={t("{{task}}: notification", { task: t(label) })}
												value={notify}
												disabled={!loaded || !settings.enabled}
												onValueChange={(value) =>
													save({ notifications_categories: [{ category, notify: value }] })
												}
											/>
										</View>
										<View className="items-center gap-1">
											<Text className="text-ink-dull text-xs">{t("Sound")}</Text>
											<Switch
												accessibilityLabel={t("{{task}}: sound", { task: t(label) })}
												value={sound}
												disabled={!loaded || !settings.enabled || !settings.sounds || !notify}
												onValueChange={(value) =>
													save({ notifications_categories: [{ category, sound: value }] })
												}
											/>
										</View>
									</View>
								}
							/>
						);
					})}
				</SettingsGroup>
			</SettingsList>
		</View>
	);
}
