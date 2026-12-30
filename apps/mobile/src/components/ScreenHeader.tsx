import { Pressable, Text, View } from "react-native";
import { ArrowLeft } from "phosphor-react-native";
import { useTranslation } from "react-i18next";
import { useColors } from "../theme/AppTheme";

/** Title and way back of a screen that opens over the tabs. The title may take two lines in a large font. */
export function ScreenHeader({ title, onBack }: { title: string; onBack: () => void }) {
	const colors = useColors();
	const { t } = useTranslation("common");
	return (
		<View className="flex-row items-center gap-2 px-2 border-b border-app-line">
			<Pressable
				accessibilityRole="button"
				accessibilityLabel={t("Go back")}
				onPress={onBack}
				className="min-h-[48px] min-w-[48px] items-center justify-center"
			>
				<ArrowLeft size={22} color={colors.ink.DEFAULT} weight="bold" />
			</Pressable>
			<Text accessibilityRole="header" numberOfLines={2} className="flex-1 text-ink text-xl font-semibold py-1">
				{title}
			</Text>
		</View>
	);
}
