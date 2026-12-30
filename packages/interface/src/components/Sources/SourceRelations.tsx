import type { RelatedSourceGroup, RelatedSourceItemsOutput } from "@wingdrive/ts-client";
import { useLibraryQuery } from "../../contexts/WingDriveContext";
import { uiLocale, useTranslation } from "../../i18n";
import { SourceDataRow } from "./SourceDataRow";

/** Related items a "Show more" adds to a group. */
export const RELATED_PAGE_SIZE = 50;

/** The first page of every relation of an item. Opening more pages asks for one group only. */
export function useRelatedGroups(sourceId: string, itemId: string) {
	return useLibraryQuery({
		type: "sources.related",
		input: { source_id: sourceId, item_id: itemId, limit: null, cursor: null },
	});
}

/** Items in all groups that are not parents, and whether there are more than that. */
export function countRelated({ groups }: RelatedSourceItemsOutput): { count: number; capped: boolean } {
	const shown = groups.filter((group) => group.direction !== "parent");
	return {
		count: shown.reduce((sum, group) => sum + group.count, 0),
		capped: shown.some((group) => group.count_capped),
	};
}

interface PageProps {
	sourceId: string;
	itemId: string;
	/** Pages after this one to show. */
	pages: number;
	onShowMore: () => void;
	onOpen: (itemId: string) => void;
}

/** The items of one page, and below them the next page or the button that asks for it. */
function RelatedItems({ group, ...page }: PageProps & { group: RelatedSourceGroup }) {
	const { t } = useTranslation("navigation");
	return (
		<>
			{group.items.map((item) => (
				<li key={item.id}>
					<SourceDataRow
						title={item.title}
						subtitle={item.subtitle}
						preview={item.preview}
						date={item.date}
						quarantined={item.quarantined}
						onSelect={() => page.onOpen(item.id)}
					/>
				</li>
			))}
			{group.next_cursor &&
				(page.pages > 0 ? (
					<NextPage {...page} pages={page.pages - 1} cursor={group.next_cursor} />
				) : (
					<li>
						<button
							type="button"
							onClick={page.onShowMore}
							className="text-link hover:text-link/80 px-3 py-1.5 text-xs transition-colors"
						>
							{t("sources.related.showMore")}
						</button>
					</li>
				))}
		</>
	);
}

function NextPage({ cursor, ...page }: PageProps & { cursor: string }) {
	const { t } = useTranslation("navigation");
	const { data, error, refetch } = useLibraryQuery({
		type: "sources.related",
		input: { source_id: page.sourceId, item_id: page.itemId, limit: RELATED_PAGE_SIZE, cursor },
	});
	const group = data?.groups[0];
	if (group) return <RelatedItems {...page} group={group} />;
	if (data) return null;
	return (
		<li className="text-ink-faint px-3 py-1.5 text-xs">
			{error ? <LoadFailed error={error} onRetry={() => void refetch()} /> : t("common.loadingMore")}
		</li>
	);
}

/** Says that related items could not be read, which is not the same as having none. */
export function LoadFailed({ error, onRetry }: { error: unknown; onRetry: () => void }) {
	const { t } = useTranslation("navigation");
	return (
		<span className="text-ink-faint text-xs">
			{t("sources.related.loadFailed", { error: String(error) })}{" "}
			<button type="button" onClick={onRetry} className="text-ink underline">
				{t("common.retry")}
			</button>
		</span>
	);
}

/** One relation of the open item: what the related items are, which way it goes, and the items. */
export function RelatedGroup({ group, ...page }: PageProps & { group: RelatedSourceGroup }) {
	const { t } = useTranslation("navigation");
	// An adapter names its own models, so one without a translation shows the name it gave.
	const label = t(`sources.related.models.${group.model}`, {
		count: group.count || 1,
		defaultValue: group.label,
	});
	const direction = t(`sources.related.direction.${group.direction}`, { count: group.count || 1 });
	const count = group.count.toLocaleString(uiLocale());
	return (
		<section aria-label={`${label}. ${direction}`} data-relation={group.key}>
			<h3 className="text-ink flex items-baseline gap-2 text-sm font-semibold">
				{label}
				{group.direction !== "parent" && (
					<span className="text-ink-faint text-xs font-normal">
						{group.count_capped ? t("sources.related.capped", { formattedCount: count }) : count}
					</span>
				)}
			</h3>
			<p className="text-ink-faint text-xs">{direction}</p>
			{group.parent_deleted ? (
				<p className="text-ink-dull py-2 text-sm">{t("sources.related.parentDeleted")}</p>
			) : (
				<ul className="-mx-3 mt-1">
					<RelatedItems {...page} group={group} />
				</ul>
			)}
		</section>
	);
}
