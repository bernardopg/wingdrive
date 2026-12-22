import React from "react";
import { useTranslation } from "react-i18next";
import { Switch } from "./Switch";
import { SettingsRow, SettingsRowProps } from "./SettingsRow";

interface SettingsToggleProps extends Omit<SettingsRowProps, "trailing" | "onPress" | "disabled"> {
	value: boolean;
	disabled?: boolean;
	onValueChange: (value: boolean) => void;
}

export function SettingsToggle({
	value,
	disabled,
	onValueChange,
	...props
}: SettingsToggleProps) {
	const { t } = useTranslation("common");
	return (
		<SettingsRow
			{...props}
			trailing={
				<Switch
					// The label is a sibling of the switch, so screen readers would read only "switch, on".
					accessibilityLabel={t(props.label)}
					value={value}
					disabled={disabled}
					onValueChange={onValueChange}
				/>
			}
		/>
	);
}
