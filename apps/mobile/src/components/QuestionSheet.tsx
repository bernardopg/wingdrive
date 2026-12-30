import type { ReactNode } from "react";
import { ActivityIndicator, Modal, Platform, Pressable, Text, View } from "react-native";
import { FullWindowOverlay } from "react-native-screens";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";
import { useQuestionsBehind } from "../stores/questions";
import { useColors } from "../theme/AppTheme";

/**
 * Above every screen, for a question that the app asks by itself. On iOS a second `Modal` cannot
 * open over one that is already presented. `onBack` is the back button of Android.
 */
export function QuestionOverlay({ onBack, children }: { onBack: () => void; children: ReactNode }) {
	if (Platform.OS === "ios") return <FullWindowOverlay>{children}</FullWindowOverlay>;
	return (
		<Modal transparent animationType="fade" onRequestClose={onBack}>
			{children}
		</Modal>
	);
}

/** The sheet of a question. Only its buttons answer: a stray tap beside it must not. */
export function QuestionSheet({ children }: { children: ReactNode }) {
	const insets = useSafeAreaInsets();
	return (
		<View className="flex-1 bg-black/60 justify-end" accessibilityViewIsModal>
			<View
				className="bg-app-box border-t border-app-line rounded-t-2xl px-5 pt-5 max-h-[90%]"
				style={{ paddingBottom: insets.bottom + 12 }}
			>
				{children}
			</View>
		</View>
	);
}

/** Says that the next question comes after this one, or nothing. */
export function QuestionsBehind() {
	const { t } = useTranslation("common");
	const count = useQuestionsBehind();
	if (count === 0) return null;
	return (
		<Text className="text-ink-dull text-sm text-center mb-2">
			{count === 1 ? t("1 more question comes after this one") : t("{{count}} more questions come after this one", { count })}
		</Text>
	);
}

/** A button over the whole width. It grows with its text, which is long in some languages and font sizes. */
export function WideButton({
	label,
	variant = "gray",
	busy = false,
	disabled = false,
	onPress,
}: {
	/** Already translated */
	label: string;
	variant?: "accent" | "gray" | "plain";
	busy?: boolean;
	disabled?: boolean;
	onPress: () => void;
}) {
	const colors = useColors();
	const style = {
		accent: { box: "bg-accent", text: "text-accent-ink", spinner: colors.accent.ink },
		gray: { box: "bg-app-button border border-app-line", text: "text-ink", spinner: colors.ink.DEFAULT },
		plain: { box: "", text: "text-link", spinner: colors.link },
	}[variant];
	return (
		<Pressable
			accessibilityRole="button"
			accessibilityLabel={label}
			accessibilityState={{ busy, disabled: disabled || busy }}
			disabled={disabled || busy}
			onPress={onPress}
			className={`min-h-[48px] px-4 py-2 items-center justify-center rounded-xl ${style.box} ${disabled ? "opacity-50" : ""}`}
		>
			{busy ? <ActivityIndicator color={style.spinner} /> : <Text className={`${style.text} text-base font-medium text-center`}>{label}</Text>}
		</Pressable>
	);
}
