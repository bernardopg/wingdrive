import { CaretDown, CaretRight, Warning } from "@phosphor-icons/react";
import type { SearchSourcesOutput } from "@wingdrive/ts-client";
import clsx from "clsx";
import { useState } from "react";
import { useNavigate } from "react-router";
import { useAdapterIcons } from "../../hooks/useAdapterIcons";
import { uiLocale, useTranslation } from "../../i18n";
import { SnippetText } from "./SnippetText";
import { SourceTypeIcon } from "./SourceTypeIcon";
import { freshnessText } from "./sourceFreshness";
import { countMatches, groupHitsBySource, incompleteSources, sourceItemLink } from "./sourceSearch";

/** Hits each source shows before "Show all" opens the source. */
export const HITS_PER_SOURCE = 5;

function formatDate(iso: string): string {
	const date = new Date(iso);
	return Number.isNaN(date.getTime())
		? iso
		: date.toLocaleDateString(uiLocale(), { year: "numeric", month: "short", day: "numeric" });
}

interface SourceSearchResultsProps {
	query: string;
	found: SearchSourcesOutput;
}

/**
 * Items of the library's sources that match the Explorer search, grouped by source with how
 * current each one is. A source that could not refresh is named even without a match, because
 * the item a person looks for may be one it has not brought in yet.
 * Opening a hit shows it selected in its source, with the same words searched.
 */
export function SourceSearchResults({ query, found }: SourceSearchResultsProps) {
	const { t } = useTranslation("explorer");
	const navigate = useNavigate();
	const { getIcon } = useAdapterIcons();
	const [open, setOpen] = useState(true);

	const groups = groupHitsBySource(found, HITS_PER_SOURCE);
	const incomplete = incompleteSources(found)
		.map(({ source }) => source.name)
		.join(", ");
	const missing = incomplete && (
		<p role="status" className="text-status-warning px-4 pb-2 text-xs">
			{t("sourceResults.incomplete", { names: incomplete })}
		</p>
	);
	if (groups.length === 0) {
		return missing ? <div className="border-sidebar-line/30 shrink-0 border-b pt-2">{missing}</div> : null;
	}

	return (
		<section
			aria-label={t("sourceResults.title")}
			className="border-sidebar-line/30 max-h-[45%] shrink-0 overflow-y-auto border-b"
		>
			<button
				type="button"
				aria-expanded={open}
				onClick={() => setOpen((value) => !value)}
				className="text-ink-dull hover:text-ink flex w-full items-center gap-1.5 px-4 py-2 text-left text-xs font-medium transition-colors"
			>
				{open ? <CaretDown className="text-symbol size-3" weight="bold" /> : <CaretRight className="text-symbol size-3" weight="bold" />}
				{t("sourceResults.heading", { count: countMatches(found) })}
			</button>
			{open && missing}
			{open && (
				<div className="space-y-3 px-3 pb-3">
					{groups.map(({ searched: { source, pending_count }, ...group }) => (
						<div key={source.id}>
							<div className="flex items-center gap-2 px-1 pb-1">
								<SourceTypeIcon type={source.data_type} svg={getIcon(source.adapter_id)} size="sm" />
								<span className="min-w-0 flex-1 text-xs">
									<span className="text-ink block truncate font-semibold">{source.name}</span>
									<span className={clsx("block", source.stale ? "text-status-warning" : "text-ink-faint")}>
										{[
											freshnessText(source),
											pending_count > 0 && t("sourceResults.pending", { count: pending_count }),
										]
											.filter(Boolean)
											.join(" · ")}
									</span>
								</span>
								<button
									type="button"
									onClick={() => navigate(sourceItemLink(source.id, query))}
									className="text-link hover:text-link/80 shrink-0 text-xs transition-colors"
								>
									{group.hidden > 0
										? t("sourceResults.showAllMore", { count: group.hidden })
										: t("sourceResults.openSource")}
								</button>
							</div>
							<ul>
								{group.hits.map((hit) => (
									<li key={hit.id}>
										<button
											type="button"
											onClick={() => navigate(sourceItemLink(hit.source_id, query, hit.id))}
											className="hover:bg-app-hover flex w-full min-w-0 flex-col gap-0.5 rounded-lg px-3 py-2 text-left transition-colors"
										>
											<span className="flex min-w-0 items-baseline gap-2">
												<span className="text-ink min-w-0 flex-1 truncate text-sm">{hit.title}</span>
												{hit.flagged && (
													<span
														role="img"
														title={t("sourceResults.flagged")}
														aria-label={t("sourceResults.flagged")}
														className="shrink-0 self-center text-status-warning"
													>
														<Warning className="size-3.5" weight="fill" />
													</span>
												)}
												{hit.date && (
													<span className="text-ink-faint shrink-0 text-[11px]">{formatDate(hit.date)}</span>
												)}
											</span>
											{hit.subtitle && <span className="text-ink-faint truncate text-xs">{hit.subtitle}</span>}
											{(hit.snippet ?? hit.preview) && (
												<span className="text-ink-faint/80 line-clamp-2 text-xs">
													{hit.snippet ? <SnippetText snippet={hit.snippet} /> : hit.preview}
												</span>
											)}
										</button>
									</li>
								))}
							</ul>
						</div>
					))}
				</div>
			)}
		</section>
	);
}
