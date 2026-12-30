import { ShieldWarning } from "@phosphor-icons/react";
import { useTranslation } from "../../i18n";

/**
 * Says that the safety screening quarantined an item. Stands next to every title or text of the
 * item, because the text may be written to give instructions to whoever reads it.
 */
export function QuarantineMark() {
	const { t } = useTranslation("navigation");
	return (
		<span
			title={t("sources.quarantinedHint")}
			className="text-status-error inline-flex shrink-0 items-center gap-1 self-center text-[11px] font-medium"
		>
			<ShieldWarning className="size-3.5" weight="fill" aria-hidden />
			{t("sources.quarantined")}
		</span>
	);
}
