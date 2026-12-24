import { CheckCircle, MinusCircle, Warning, WarningOctagon } from "phosphor-react-native";
import { Text, View } from "react-native";
import { useColors } from "../theme/AppTheme";
import type { Colors } from "../theme/palette";

/** How serious a state is, from nothing to report to a failure the user has to handle. */
export type Severity = "ok" | "offline" | "warning" | "error";

// Each state has its own shape and text, so the color never carries the meaning alone.
const STYLES = {
	ok: { Icon: CheckCircle, color: (colors: Colors) => colors.status.success, text: "text-status-success" },
	offline: { Icon: MinusCircle, color: (colors: Colors) => colors.symbol.DEFAULT, text: "text-ink-dull" },
	warning: { Icon: Warning, color: (colors: Colors) => colors.status.warning, text: "text-status-warning" },
	error: { Icon: WarningOctagon, color: (colors: Colors) => colors.status.error, text: "text-status-error" },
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
	const colors = useColors();
	const { Icon, color, text } = STYLES[severity];
	return (
		<View
			accessible
			accessibilityLabel={label}
			testID={`status-${severity}`}
			className="flex-row items-center gap-1.5"
		>
			<Icon size={size} color={color(colors)} weight="fill" />
			{!iconOnly && <Text className={`text-sm ${text}`}>{label}</Text>}
		</View>
	);
}
