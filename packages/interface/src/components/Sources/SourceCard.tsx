import clsx from "clsx";
import { useNavigate } from "react-router";
import { useAdapterIcons } from "../../hooks/useAdapterIcons";
import { SourceTypeIcon } from "./SourceTypeIcon";
import { SourceStatusBadge } from "./SourceStatusBadge";
import type { SourceInfo } from "@wingdrive/ts-client";
import { useTranslation } from "../../i18n";
import { freshnessText } from "./sourceFreshness";

interface SourceCardProps {
	source: SourceInfo;
}

export function SourceCard({ source }: SourceCardProps) {
	const { t } = useTranslation("dialogs");
	const navigate = useNavigate();
	const { getIcon } = useAdapterIcons();

	return (
		<button
			onClick={() => navigate(`/sources/${source.id}`)}
			className="border-app-line bg-app-box hover:border-app-line/80 hover:bg-app-hover group relative rounded-lg border p-4 text-left transition-all"
		>
			<div className="mb-3 flex items-center gap-3">
				<SourceTypeIcon type={source.data_type} svg={getIcon(source.adapter_id)} size="md" />
				<div className="min-w-0 flex-1">
					<h3 className="text-ink truncate text-sm font-medium">
						{source.name}
					</h3>
					<p className="text-ink-faint text-xs">{source.adapter_id}</p>
				</div>
				<SourceStatusBadge status={source.status} />
			</div>

			<div className="text-ink-faint flex items-center justify-between gap-3 text-xs">
				<span className="shrink-0">
					{t("sources.itemCount", { count: source.item_count, formattedCount: source.item_count.toLocaleString() })}
				</span>
				<span className={clsx("min-w-0 text-right", source.stale && "text-status-warning")}>
					{freshnessText(source)}
				</span>
			</div>
		</button>
	);
}
