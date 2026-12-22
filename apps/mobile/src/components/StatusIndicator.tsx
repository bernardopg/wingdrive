import { CheckCircle, MinusCircle, Warning, WarningOctagon } from "phosphor-react-native";
import { Text, View } from "react-native";

/** How serious a state is, from nothing to report to a failure the user has to handle. */
export type Severity = "ok" | "offline" | "warning" | "error";

// Each state has its own shape and text, so the color never carries the meaning alone.
const STYLES = {
	ok: { Icon: CheckCircle, color: "#22c55e", text: "text-green-500" },
	offline: { Icon: MinusCircle, color: "hsl(235, 10%, 55%)", text: "text-ink-dull" },
	warning: { Icon: Warning, color: "#eab308", text: "text-yellow-500" },
	error: { Icon: WarningOctagon, color: "#ef4444", text: "text-red-500" },
} as const;

/**
 * A state shown as a shape, a color and its (already translated) text. `iconOnly` hides the text
 * where the row says it already; screen readers still hear it.
 */
export function StatusIndicator({
	severity,
	label,
	iconOnly = false,
	size = 16,
}: {
	severity: Severity;
	label: string;
	iconOnly?: boolean;
	size?: number;
}) {
	const { Icon, color, text } = STYLES[severity];
	return (
		<View
			accessible
			accessibilityLabel={label}
			testID={`status-${severity}`}
			className="flex-row items-center gap-1.5"
		>
			<Icon size={size} color={color} weight="fill" />
			{!iconOnly && <Text className={`text-sm ${text}`}>{label}</Text>}
		</View>
	);
}
