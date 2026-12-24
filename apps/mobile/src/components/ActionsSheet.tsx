import type { ReactNode } from "react";
import { Modal, Pressable, ScrollView, Text as NativeText, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { LocalizedText as Text } from "../i18n/LocalizedText";

export interface SheetAction {
	/** Identifies the row when two labels can be the same, such as device names */
	key?: string;
	label: string;
	icon: ReactNode;
	onPress: () => void;
	destructive?: boolean;
}

/** Bottom sheet with a list of actions for the item named in `title`. */
export function ActionsSheet({
	title,
	note,
	actions,
	onClose,
}: {
	title: string;
	/** Shown under the title, such as why there is nothing to choose */
	note?: string;
	actions: SheetAction[];
	onClose: () => void;
}) {
	const insets = useSafeAreaInsets();
	return (
		<Modal transparent animationType="fade" onRequestClose={onClose}>
			<Pressable className="flex-1 bg-black/60 justify-end" onPress={onClose}>
				<Pressable
					className="bg-app-box border-t border-app-line rounded-t-2xl pt-2 max-h-[85%]"
					style={{ paddingBottom: insets.bottom + 8 }}
					onPress={() => {}}
				>
					<NativeText className="text-ink-dull text-sm px-5 py-3" numberOfLines={1}>
						{title}
					</NativeText>
					{note && <Text className="text-ink px-5 pb-3">{note}</Text>}
					<ScrollView keyboardShouldPersistTaps="handled">
						{actions.map((action) => (
							<Pressable
								key={action.key ?? action.label}
								accessibilityRole="button"
								onPress={() => {
									onClose();
									action.onPress();
								}}
								className="flex-row items-center gap-4 px-5 py-4 active:bg-app-hover"
							>
								<View className="w-6 items-center">{action.icon}</View>
								<Text
									className={`text-base ${action.destructive ? "text-status-error" : "text-ink"}`}
								>
									{action.label}
								</Text>
							</Pressable>
						))}
					</ScrollView>
				</Pressable>
			</Pressable>
		</Modal>
	);
}
