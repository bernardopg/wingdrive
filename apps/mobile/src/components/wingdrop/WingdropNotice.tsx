import { useEffect } from "react";
import { AccessibilityInfo, Platform, Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";
import { StatusIndicator } from "../StatusIndicator";
import type { Notice } from "./wingdropLogic";

export const NOTICE_MS = 6000;

/** Short message at the top of the screen that leaves by itself. Tapping it opens the transfers. */
export function WingdropNotice({
	notice,
	onOpen,
	onDismiss,
}: {
	notice: Notice;
	onOpen: () => void;
	onDismiss: () => void;
}) {
	const { t } = useTranslation("common");
	const insets = useSafeAreaInsets();
	const message = t(notice.key, { ...notice.values });
	// Fixed reasons of the core have a translation; anything else is shown as it came.
	const detail = notice.detail && t(notice.detail.key, { ...notice.detail.values });
	const spoken = detail ? `${message}. ${detail}` : message;

	useEffect(() => {
		// Android reads the live region below; iOS has none.
		if (Platform.OS === "ios") AccessibilityInfo.announceForAccessibility(spoken);
	}, [spoken]);

	useEffect(() => {
		const timer = setTimeout(onDismiss, NOTICE_MS);
		return () => clearTimeout(timer);
	}, [notice.id, onDismiss]);

	return (
		<View
			pointerEvents="box-none"
			accessibilityLiveRegion="polite"
			style={{ position: "absolute", top: insets.top + 8, left: 12, right: 12, zIndex: 1000 }}
		>
			<Pressable
				accessibilityRole="button"
				accessibilityLabel={spoken}
				accessibilityHint={t("Shows the transfers")}
				onPress={onOpen}
				className="flex-row items-center gap-3 bg-app-box border border-app-line rounded-2xl px-4 py-3"
			>
				<StatusIndicator severity={notice.severity} label={message} iconOnly size={22} />
				<View className="flex-1">
					<Text className="text-ink font-medium">{message}</Text>
					{detail && (
						<Text className="text-ink-dull text-sm" numberOfLines={3}>
							{detail}
						</Text>
					)}
				</View>
			</Pressable>
		</View>
	);
}
