import type { ReactNode } from "react";
import { Pressable, Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { Check, CircleIcon, Info, RadioButton } from "phosphor-react-native";
import type { Role } from "@wingdrive/ts-client/generated/types";
import { useColors } from "../../theme/AppTheme";
import { roleText } from "./accessLogic";

/** One of several answers. The description says what it does, before the person takes it. */
export function OptionRow({
	label,
	description,
	selected,
	disabled,
	onPress,
}: {
	/** Already translated, like the description */
	label: string;
	description: string;
	selected: boolean;
	disabled?: boolean;
	onPress: () => void;
}) {
	const colors = useColors();
	const Icon = selected ? RadioButton : CircleIcon;
	return (
		<Pressable
			accessibilityRole="radio"
			accessibilityLabel={`${label.replace(/\.$/, "")}. ${description}`}
			accessibilityState={{ checked: selected, disabled }}
			disabled={disabled}
			onPress={onPress}
			className={`min-h-[56px] flex-row items-start gap-3 rounded-xl border px-3 py-3 mb-2 ${
				selected ? "border-accent bg-accent/10" : "border-app-line bg-app-dark-box"
			}`}
		>
			<Icon size={24} color={selected ? colors.link : colors.symbol.DEFAULT} weight={selected ? "fill" : "regular"} />
			<View className="flex-1">
				<Text className="text-ink text-base font-medium">{label}</Text>
				<Text className="text-ink-dull text-sm mt-0.5">{description}</Text>
			</View>
		</Pressable>
	);
}

/** Picks a role. `null` is no access. The chips wrap when the font is large. */
export function RolePicker<T extends Role | null>({
	of,
	value,
	options,
	disabled,
	onChange,
}: {
	/** What the role is for, as screen readers say it */
	of: string;
	/** `undefined` while nothing was picked */
	value: T | undefined;
	options: readonly T[];
	disabled?: boolean;
	onChange: (role: T) => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	return (
		<View accessibilityRole="radiogroup" className="flex-row flex-wrap gap-2">
			{options.map((role) => {
				const text = t(roleText(role));
				const selected = role === value;
				return (
					<Pressable
						key={role ?? "none"}
						accessibilityRole="radio"
						accessibilityLabel={`${of}: ${text}`}
						accessibilityState={{ checked: selected, disabled }}
						disabled={disabled}
						onPress={() => onChange(role)}
						className={`min-h-[44px] flex-row items-center gap-1 rounded-xl border px-2.5 py-2 ${
							selected ? "border-accent bg-accent" : "border-app-line bg-app-button"
						} ${disabled ? "opacity-50" : ""}`}
					>
						{selected && <Check size={16} color={colors.accent.ink} weight="bold" />}
						<Text className={selected ? "text-accent-ink font-medium" : "text-ink"}>{text}</Text>
					</Pressable>
				);
			})}
		</View>
	);
}

/** Something to know before or after an answer. It is no warning and no error, and does not look like one. */
export function Hint({ children }: { children: ReactNode }) {
	const colors = useColors();
	return (
		<View accessible className="flex-row items-start gap-2 py-1.5">
			<Info size={18} color={colors.symbol.DEFAULT} />
			<Text className="flex-1 text-ink-dull text-sm">{children}</Text>
		</View>
	);
}

/** The digits that both devices show. Large enough to compare across a table, and read out one by one. */
export function LibraryCode({ code }: { code: string }) {
	const { t } = useTranslation("common");
	return (
		<View
			accessible
			accessibilityLabel={t("Code: {{digits}}", { digits: code.replaceAll(" ", "").split("").join(" ") })}
			className="flex-row flex-wrap justify-center gap-x-3 rounded-xl border border-app-line bg-app-dark-box px-3 py-3 my-2"
		>
			{code.split(" ").map((digits, index) => (
				<Text key={index} className="text-ink text-[28px] leading-[36px] font-bold" style={{ fontVariant: ["tabular-nums"] }}>
					{digits}
				</Text>
			))}
		</View>
	);
}
