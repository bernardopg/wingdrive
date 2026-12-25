import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React, { FC } from "react";
import { Switch as RNSwitch, SwitchProps, View } from "react-native";
import { useColors } from "../../theme/AppTheme";

export const Switch: FC<SwitchProps> = (props) => {
	const colors = useColors();
	return (
		<RNSwitch
			trackColor={{
				false: colors.app.line,
				true: colors.accent.DEFAULT,
			}}
			thumbColor={props.value ? colors.accent.ink : colors.ink.dull}
			ios_backgroundColor={colors.app.line}
			{...props}
		/>
	);
};

interface SwitchContainerProps extends SwitchProps {
	title: string;
	description?: string;
}

export const SwitchContainer: FC<SwitchContainerProps> = ({
	title,
	description,
	...props
}) => {
	return (
		<View className="flex-row items-center justify-between py-3">
			<View className="flex-1 pr-4">
				<Text className="text-sm font-medium text-ink">{title}</Text>
				{description && (
					<Text className="mt-1 text-sm text-ink-dull">
						{description}
					</Text>
				)}
			</View>
			<Switch {...props} />
		</View>
	);
};
