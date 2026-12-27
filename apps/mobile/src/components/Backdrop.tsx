import { Pressable, StyleSheet } from "react-native";
import { useTranslation } from "react-i18next";

/**
 * Dark area behind a sheet or dialog; a tap closes it. Render it before the content, as its
 * sibling: iOS hides everything inside a `Pressable` from VoiceOver, so content placed in the
 * backdrop could not be reached.
 */
export function Backdrop({ onPress }: { onPress: () => void }) {
	const { t } = useTranslation("common");
	return (
		<Pressable
			accessibilityRole="button"
			accessibilityLabel={t("Close")}
			className="bg-black/60"
			style={StyleSheet.absoluteFill}
			onPress={onPress}
		/>
	);
}
