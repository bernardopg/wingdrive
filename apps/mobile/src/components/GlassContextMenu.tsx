import { LocalizedText as Text } from "../i18n/LocalizedText";
import React, { useState, cloneElement, isValidElement } from "react";
import { View, Pressable, Modal, Platform, StyleSheet } from "react-native";
import { BlurView } from "expo-blur";
import {
	LiquidGlassView,
	isLiquidGlassSupported,
} from "@callstack/liquid-glass";
import type { ReactNode } from "react";
import { withAlpha } from "../theme/colors";
import { useColors, useScheme } from "../theme/AppTheme";

/** Fixed: with a minimum width, a label on two lines pushes the last item out of the menu. */
const MENU_WIDTH = 232;

export interface MenuItem {
	label: string;
	onPress: () => void;
	icon?: ReactNode;
	active?: boolean;
}

interface GlassContextMenuProps {
	trigger: ReactNode;
	items: MenuItem[];
	className?: string;
}

export function GlassContextMenu({
	trigger,
	items,
	className,
}: GlassContextMenuProps) {
	const colors = useColors();
	const scheme = useScheme();
	const [visible, setVisible] = useState(false);

	const handleItemPress = (item: MenuItem) => {
		item.onPress();
		setVisible(false);
	};

	const menuContent = (
		<View className="py-2">
			{items.map((item, index) => (
				<Pressable
					accessibilityRole="button"
					key={index}
					onPress={() => handleItemPress(item)}
					className={`px-4 py-3 flex-row items-center gap-3 active:bg-app-hover ${
						item.active ? "bg-accent/10" : ""
					}`}
				>
					{item.icon && (
						<View className="w-5 h-5 items-center justify-center">
							{item.icon}
						</View>
					)}
					<Text
						className={`flex-1 ${item.active ? "text-link font-medium" : "text-ink"}`}
					>
						{item.label}
					</Text>
				</Pressable>
			))}
		</View>
	);

	const handleTriggerPress = () => setVisible(true);

	const triggerElement = isValidElement(trigger)
		? cloneElement(trigger as React.ReactElement<any>, {
				onPress: handleTriggerPress,
				className: className,
		  })
		: (
			<Pressable accessibilityRole="button" onPress={handleTriggerPress} className={className}>
				{trigger}
			</Pressable>
		);

	return (
		<>
			{triggerElement}

			<Modal
				visible={visible}
				transparent
				animationType="fade"
				onRequestClose={() => setVisible(false)}
			>
				<Pressable
					accessibilityRole="button"
					style={StyleSheet.absoluteFill}
					onPress={() => setVisible(false)}
					className="bg-black/50"
				>
					<View className="flex-1" />
				</Pressable>

				{isLiquidGlassSupported ? (
					<View
						style={{
							position: "absolute",
							top: 60,
							right: 16,
						}}
					>
						<LiquidGlassView
							interactive
							effect="regular"
							colorScheme={scheme}
							style={{
								borderRadius: 16,
								overflow: "hidden",
								width: MENU_WIDTH,
							}}
						>
							{menuContent}
						</LiquidGlassView>
					</View>
				) : (
					<View
						style={{
							position: "absolute",
							top: 60,
							right: 16,
							borderRadius: 16,
							overflow: "hidden",
							width: MENU_WIDTH,
						}}
					>
						<BlurView
							intensity={80}
							tint={scheme}
							style={{
								borderWidth: 1,
								borderColor: withAlpha(colors.ink.faint, 0.3),
								borderRadius: 16,
							}}
						>
							{/* Android does not blur here, so the file names would show through the menu. */}
							<View className={`absolute inset-0 ${Platform.OS === "android" ? "bg-menu" : "bg-app-box/20"}`} />
							{menuContent}
						</BlurView>
					</View>
				)}
			</Modal>
		</>
	);
}

GlassContextMenu.displayName = "GlassContextMenu";
