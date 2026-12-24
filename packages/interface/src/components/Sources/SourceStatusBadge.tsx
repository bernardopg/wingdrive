import { i18n } from "../../i18n";

interface SourceStatusBadgeProps {
	status: string;
}

export function SourceStatusBadge({ status }: SourceStatusBadgeProps) {
	return (
		<span className="text-ink-faint inline-flex items-center gap-1.5 text-[11px] font-medium">
			<span
				className={`h-1.5 w-1.5 rounded-full ${
					status === "syncing"
						? "bg-accent animate-pulse"
						: status === "error"
							? "bg-status-error"
							: "bg-ink-faint"
				}`}
			/>
			{status === "syncing"
				? i18n.t("dialogs:sources.syncing")
				: status === "error"
					? i18n.t("dialogs:sources.error")
					: status === "idle"
						? i18n.t("dialogs:sources.idle")
						: status}
		</span>
	);
}
