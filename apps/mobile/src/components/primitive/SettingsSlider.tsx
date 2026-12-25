import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React from "react";
import { View } from "react-native";
import Slider from "@react-native-community/slider";
import { SettingsRow, SettingsRowProps } from "./SettingsRow";
import { useColors } from "../../theme/AppTheme";

interface SettingsSliderProps extends Omit<SettingsRowProps, "trailing"> {
	value: number;
	minimumValue?: number;
	maximumValue?: number;
	onValueChange: (value: number) => void;
	showValue?: boolean;
}

export function SettingsSlider({
	value,
	minimumValue = 0,
	maximumValue = 100,
	onValueChange,
	showValue = true,
	...props
}: SettingsSliderProps) {
	const colors = useColors();
	return (
		<SettingsRow
			{...props}
			trailing={
				<View className="flex-row items-center gap-3 flex-1 ml-4">
					<Slider
						value={value}
						minimumValue={minimumValue}
						maximumValue={maximumValue}
						onValueChange={onValueChange}
						minimumTrackTintColor={colors.accent.DEFAULT}
						maximumTrackTintColor={colors.app.line}
						thumbTintColor={colors.accent.DEFAULT}
						style={{ flex: 1, height: 40 }}
					/>
					{showValue && (
						<Text className="text-ink-dull w-10 text-right">
							{Math.round(value)}
						</Text>
					)}
				</View>
			}
		/>
	);
}
