import React, { forwardRef, useState, useEffect, useCallback } from "react";
import { TextInput, View, Pressable, type TextInputInstance, type TextInputProps } from "react-native";
import { BlurView } from "expo-blur";
import {
	LiquidGlassView,
	isLiquidGlassSupported,
} from "@callstack/liquid-glass";
import { useRouter } from "expo-router";
import { MagnifyingGlass, X } from "phosphor-react-native";
import { useTranslation } from "react-i18next";
import { withAlpha } from "../theme/colors";
import { useColors, useScheme } from "../theme/AppTheme";

interface GlassSearchBarProps extends Omit<TextInputProps, 'style' | 'onChange' | 'onChangeText'> {
	onPress?: () => void;
	onChange?: (value: string) => void;
	value?: string;
	className?: string;
	interactive?: boolean;
	debounceMs?: number;
}

export const GlassSearchBar = forwardRef<TextInputInstance, GlassSearchBarProps>(
	(
		{
			onPress,
			onChange,
			value: controlledValue,
			className,
			interactive = true,
			editable = true,
			debounceMs = 300,
			...textInputProps
		},
		ref,
	) => {
		const colors = useColors();
		const scheme = useScheme();
		const router = useRouter();
		const { t } = useTranslation('common');
		const [internalValue, setInternalValue] = useState("");
		const [debounceTimer, setDebounceTimer] = useState<ReturnType<typeof setTimeout> | null>(
			null,
		);

		const isControlled = controlledValue !== undefined;
		const currentValue = isControlled ? controlledValue : internalValue;

		const handleChange = useCallback(
			(text: string) => {
				// For controlled inputs, always call onChange immediately
				// The parent component handles the state update
				if (isControlled) {
					if (onChange) {
						onChange(text);
					}
					return;
				}

				// For uncontrolled inputs, update internal state immediately
				setInternalValue(text);

				// Clear existing timer
				if (debounceTimer) {
					clearTimeout(debounceTimer);
				}

				// Set new debounced timer only for uncontrolled inputs
				if (onChange) {
					const timer = setTimeout(() => {
						onChange(text);
					}, debounceMs);
					setDebounceTimer(timer);
				}
			},
			[isControlled, onChange, debounceMs, debounceTimer],
		);

		const handleClear = useCallback(() => {
			if (!isControlled) {
				setInternalValue("");
			}
			if (onChange) {
				onChange("");
			}
			if (debounceTimer) {
				clearTimeout(debounceTimer);
				setDebounceTimer(null);
			}
		}, [isControlled, onChange, debounceTimer]);

		const handlePress = useCallback(() => {
			if (onPress) {
				onPress();
			} else if (!editable) {
				router.push("/search");
			}
		}, [onPress, editable, router]);

		// Cleanup timer on unmount
		useEffect(() => {
			return () => {
				if (debounceTimer) {
					clearTimeout(debounceTimer);
				}
			};
		}, [debounceTimer]);

		const content = (
			<View className="flex-1 px-4 flex-row items-center gap-3">
				<MagnifyingGlass size={20} color={colors.symbol.DEFAULT} weight="bold" />
			<TextInput
				ref={ref}
				editable={editable}
				pointerEvents={editable ? "auto" : "none"}
				value={currentValue}
				onChangeText={handleChange}
				placeholder={t('Search library')}
				placeholderTextColor={colors.ink.faint}
				className="flex-1 text-ink text-base text-md"
				cursorColor={colors.accent.DEFAULT}
				{...textInputProps}
			/>
				{currentValue.length > 0 && editable && (
					<Pressable
						accessibilityRole="button"
						accessibilityLabel={t("Clear")}
						onPress={handleClear}
						className="p-1 -mr-1"
						hitSlop={{ top: 8, bottom: 8, left: 8, right: 8 }}
					>
						<X size={18} color={colors.symbol.DEFAULT} weight="bold" />
					</Pressable>
				)}
			</View>
		);

		// A field to type in is not a button, which would hide it and its clear button from VoiceOver.
		const Frame = editable ? View : Pressable;
		const press = editable
			? {}
			: { onPress: handlePress, accessibilityRole: "button" as const, accessibilityLabel: t("Search library") };

		if (isLiquidGlassSupported) {
			return (
				<Frame
					{...press}
					className={className}
					style={{ opacity: 1 }}
				>
					<LiquidGlassView
						interactive={interactive}
						effect="regular"
						colorScheme={scheme}
						style={{
							height: 48,
							borderRadius: 24,
							overflow: "hidden",
						}}
					>
						{content}
					</LiquidGlassView>
				</Frame>
			);
		}

		// Fallback for older iOS and Android
		return (
			<Frame
				{...press}
				className={`overflow-hidden ${className || ""}`}
				style={{
					height: 48,
					borderRadius: 24,
				}}
			>
				<BlurView
					intensity={80}
					tint={scheme}
					style={{
						flex: 1,
						borderWidth: 1,
						borderColor: withAlpha(colors.ink.faint, 0.3),
						borderRadius: 24,
					}}
				>
					<View className="absolute inset-0 bg-app-box/20" />
					{content}
				</BlurView>
			</Frame>
		);
	},
);

GlassSearchBar.displayName = "GlassSearchBar";
