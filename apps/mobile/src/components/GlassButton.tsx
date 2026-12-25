import type { ReactNode } from "react";
import { Pressable, View } from "react-native";
import {
	LiquidGlassView,
	isLiquidGlassSupported,
} from "@callstack/liquid-glass";
import { withAlpha } from "../theme/colors";
import { useColors, useScheme } from "../theme/AppTheme";

interface GlassButtonProps {
	onPress?: () => void;
	accessibilityLabel?: string;
	icon?: ReactNode;
	active?: boolean;
	className?: string;
	size?: number;
}

export function GlassButton({
	onPress,
	accessibilityLabel,
	icon,
	active,
	className,
	size = 40,
}: GlassButtonProps) {
	const colors = useColors();
	const scheme = useScheme();
	const iconSize = Math.round(size * 0.5);

	const content = (
		<View
			style={{
				width: size,
				height: size,
				alignItems: "center",
				justifyContent: "center",
			}}
		>
			<View
				style={{
					width: iconSize,
					height: iconSize,
					alignItems: "center",
					justifyContent: "center",
				}}
			>
				{icon}
			</View>
		</View>
	);

	if (isLiquidGlassSupported) {
		return (
			<Pressable
				accessibilityRole={accessibilityLabel ? "button" : undefined}
				accessibilityLabel={accessibilityLabel}
				onPress={onPress}
				className={className}
				style={({ pressed }) => ({
					opacity: pressed ? 0.9 : 1,
					transform: [{ scale: pressed ? 0.95 : 1 }],
				})}
			>
				<LiquidGlassView
					interactive
					effect="regular"
					colorScheme={scheme}
					tintColor={active ? withAlpha(colors.accent.DEFAULT, 0.15) : undefined}
					style={{
						width: size,
						height: size,
						borderRadius: size / 2,
						alignItems: "center",
						justifyContent: "center",
					}}
				>
					{content}
				</LiquidGlassView>
			</Pressable>
		);
	}

	// Fallback for older iOS and Android. One rounded, clipped view: expo-blur on Android does not
	// clip to borderRadius, so the old BlurView plus an inset square showed as a dark box.
	return (
		<Pressable
			accessibilityRole={accessibilityLabel ? "button" : undefined}
			accessibilityLabel={accessibilityLabel}
			onPress={onPress}
			className={className}
			android_ripple={{ color: withAlpha(colors.ink.DEFAULT, 0.12), foreground: true }}
			hitSlop={8}
			style={({ pressed }) => ({
				width: size,
				height: size,
				borderRadius: size / 2,
				overflow: "hidden",
				alignItems: "center",
				justifyContent: "center",
				backgroundColor: active ? withAlpha(colors.accent.DEFAULT, 0.2) : withAlpha(colors.app.box, 0.75),
				borderWidth: 1,
				borderColor: withAlpha(colors.ink.faint, 0.25),
				opacity: pressed ? 0.8 : 1,
			})}
		>
			<View
				style={{
					width: iconSize,
					height: iconSize,
					alignItems: "center",
					justifyContent: "center",
				}}
			>
				{icon}
			</View>
		</Pressable>
	);
}
