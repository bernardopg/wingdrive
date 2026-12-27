import { useState } from "react";
import { KeyboardAvoidingView, Modal, TextInput, View } from "react-native";
import { useTranslation } from "react-i18next";
import { LocalizedText as Text } from "../i18n/LocalizedText";
import { Backdrop } from "./Backdrop";
import { Button } from "./primitive";
import { useColors } from "../theme/AppTheme";

/** One-field text prompt; Android has no `Alert.prompt`. */
export function RenameDialog({
	title,
	initialValue,
	selectUntil,
	onSubmit,
	onClose,
}: {
	title: string;
	initialValue: string;
	/** Selects only the first characters, such as a file name without its extension */
	selectUntil?: number;
	onSubmit: (value: string) => void;
	onClose: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const [value, setValue] = useState(initialValue);
	// Applied once on focus, then left to the user.
	const [selection, setSelection] = useState<{ start: number; end: number } | undefined>(
		selectUntil === undefined ? undefined : { start: 0, end: selectUntil },
	);
	const trimmed = value.trim();

	return (
		<Modal transparent animationType="fade" onRequestClose={onClose}>
			<KeyboardAvoidingView behavior="padding" className="flex-1 items-center justify-center px-6">
				<Backdrop onPress={onClose} />
				<View className="w-full bg-app-box border border-app-line rounded-2xl p-5">
					<Text className="text-ink text-lg font-semibold mb-4">{title}</Text>
					<TextInput
						// Not `value`: writing it back dropped a letter of fast typing on iOS.
						defaultValue={initialValue}
						onChangeText={setValue}
						autoFocus
						selectTextOnFocus={selectUntil === undefined}
						selection={selection}
						onSelectionChange={() => selection && setSelection(undefined)}
						maxLength={64}
						className="h-12 px-4 rounded-xl border border-app-line text-ink"
						placeholderTextColor={colors.ink.faint}
					/>
					<View className="flex-row gap-3 mt-5">
						<View className="flex-1">
							<Button variant="gray" onPress={onClose}>
								<Text className="text-ink font-medium">{t("Cancel")}</Text>
							</Button>
						</View>
						<View className="flex-1">
							<Button
								variant="accent"
								disabled={!trimmed || trimmed === initialValue}
								onPress={() => onSubmit(trimmed)}
							>
								<Text className="text-accent-ink font-medium">{t("Save")}</Text>
							</Button>
						</View>
					</View>
				</View>
			</KeyboardAvoidingView>
		</Modal>
	);
}
