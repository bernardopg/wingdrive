import { View } from "react-native";
import { cn } from "~/utils/cn";

/** A progress track. `fraction` goes from 0 to 1. */
export function ProgressBar({
	fraction,
	label,
	className,
}: {
	fraction: number;
	/** What is progressing, for screen readers */
	label?: string;
	className?: string;
}) {
	const percent = Math.round(Math.min(1, Math.max(0, fraction)) * 100);
	return (
		<View
			accessible
			accessibilityRole="progressbar"
			accessibilityLabel={label}
			accessibilityValue={{ min: 0, max: 100, now: percent }}
			className="bg-app-dark-box h-2 rounded-full overflow-hidden"
		>
			<View className={cn("h-full rounded-full", className ?? "bg-accent")} style={{ width: `${percent}%` }} />
		</View>
	);
}
