import { CaretRight, Database } from "@phosphor-icons/react";
import { useNavigate } from "react-router";
import type { SourceInfo } from "@wingdrive/ts-client";
import { useTranslation } from "../../i18n";
import { itemCountText } from "./sourceFreshness";

interface SourcePathBarProps {
	source: SourceInfo;
}

export function SourcePathBar({ source }: SourcePathBarProps) {
	const { t } = useTranslation("navigation");
	const navigate = useNavigate();

	return (
		<div
			className="border-app-line/50 bg-app-overlay/80 flex h-8 items-center gap-1.5 rounded-full border px-3 backdrop-blur-xl"
		>
			<Database size={14} className="text-symbol shrink-0" />

			<button
				onClick={() => navigate("/sources")}
				className="text-sidebar-ink-dull hover:text-sidebar-ink whitespace-nowrap text-xs font-medium transition-colors"
			>
				{t("ui.sources")}
			</button>

			<CaretRight size={12} className="text-symbol shrink-0 opacity-50" />

			<span className="text-sidebar-ink whitespace-nowrap text-xs font-medium">
				{source.name}
			</span>

			<span className="text-ink-faint ml-1 whitespace-nowrap text-[11px]">
				{itemCountText(source)}
			</span>
		</div>
	);
}
