import { ArrowLeft, X } from "@phosphor-icons/react";
import { CircleButton } from "@wingdrive/primitives";
import { useEffect, useRef, useState } from "react";
import { useLibraryQuery } from "../../contexts/WingDriveContext";
import { uiLocale, useTranslation } from "../../i18n";
import { QuarantineMark } from "./QuarantineMark";
import { countRelated, LoadFailed, RelatedGroup, useRelatedGroups } from "./SourceRelations";
import { useRestoredScroll, type SourceView } from "./sourceViews";

/** Characters of an item's text the panel renders; a whole coding session can be far longer. */
export const ITEM_TEXT_LIMIT = 20_000;

function formatDateTime(iso: string): string {
	const date = new Date(iso);
	return Number.isNaN(date.getTime())
		? iso
		: date.toLocaleString(uiLocale(), { dateStyle: "long", timeStyle: "short" });
}

/** What the panel shows of the item: how far it is scrolled and which related pages are open. */
export type PanelView = Pick<SourceView, "panelTop" | "pages">;

/** The item a person came from, as the button that goes back names it. */
export interface OpenedFrom {
	title: string;
	quarantined: boolean;
}

interface SourceItemPanelProps {
	sourceId: string;
	itemId: string;
	onClose: () => void;
	/** Opens an item related to this one, which is `from`, now shown as `view`. */
	onOpenRelated: (itemId: string, from: OpenedFrom, view: PanelView) => void;
	/** The item this one was opened from; adds a button that goes back to it. */
	back?: OpenedFrom & { onBack: () => void };
	/** How the panel was when the person left it. */
	restored?: PanelView;
	/** Moves the keyboard here, when what the person activated is gone with the previous item. */
	takeFocus?: boolean;
}

/** The item a person opened in a source: its title, details, whole text and related items. */
export function SourceItemPanel({
	sourceId,
	itemId,
	onClose,
	onOpenRelated,
	back,
	restored,
	takeFocus = false,
}: SourceItemPanelProps) {
	const { t } = useTranslation("navigation");
	const { data: item, isLoading, error } = useLibraryQuery({
		type: "sources.get_item",
		input: { source_id: sourceId, item_id: itemId },
	});
	const related = useRelatedGroups(sourceId, itemId);
	const [pages, setPages] = useState<Record<string, number>>(restored?.pages ?? {});
	const text = item?.preview ?? "";
	const shown = text.length > ITEM_TEXT_LIMIT ? text.slice(0, ITEM_TEXT_LIMIT) : text;

	const panelRef = useRef<HTMLElement>(null);
	const scrollRef = useRef<HTMLDivElement>(null);
	const relatedRef = useRef<HTMLDivElement>(null);
	useRestoredScroll(scrollRef, restored?.panelTop, String(Boolean(item)));
	useEffect(() => {
		if (takeFocus) panelRef.current?.focus({ preventScroll: true });
		// Only the item that opens takes the focus, not a later render of it.
		// eslint-disable-next-line react-hooks/exhaustive-deps
	}, []);

	const groups = related.data?.groups ?? [];
	const parents = groups.filter((group) => group.direction === "parent");
	const others = groups.filter((group) => group.direction !== "parent");
	const relatedCount = related.data ? countRelated(related.data) : { count: 0, capped: false };
	const section = (group: (typeof groups)[number]) => (
		<RelatedGroup
			key={group.key}
			group={group}
			sourceId={sourceId}
			itemId={itemId}
			pages={pages[group.key] ?? 0}
			onShowMore={() =>
				setPages((open) => ({ ...open, [group.key]: (open[group.key] ?? 0) + 1 }))
			}
			onOpen={(relatedId) =>
				onOpenRelated(
					relatedId,
					{ title: item?.title ?? "", quarantined: item?.quarantined ?? false },
					{ panelTop: scrollRef.current?.scrollTop ?? 0, pages },
				)
			}
		/>
	);

	return (
		<aside
			ref={panelRef}
			tabIndex={-1}
			aria-label={t("sources.itemPanel")}
			className="border-app-line/40 bg-app-box/40 flex w-[42%] min-w-[280px] max-w-2xl flex-col border-l outline-none"
		>
			<div className="border-app-line/30 flex items-start gap-2 border-b px-5 py-4">
				{back && (
					<CircleButton
						icon={ArrowLeft}
						onClick={back.onBack}
						title={t(back.quarantined ? "sources.backToQuarantinedItem" : "sources.backToItem", {
							title: back.title,
						})}
					/>
				)}
				<div className="min-w-0 flex-1">
					{item ? (
						<>
							<h2 className="text-ink text-base font-semibold break-words">{item.title}</h2>
							{/* With the title, which stays in view while the text below scrolls. */}
							{item.quarantined && <QuarantineMark />}
							{item.subtitle && <p className="text-ink-dull mt-1 text-sm break-words">{item.subtitle}</p>}
						</>
					) : (
						<p className="text-ink-faint text-sm">
							{isLoading
								? t("common.loading")
								: error
									? t("sources.itemLoadFailed", { error: String(error) })
									: t("sources.itemMissing")}
						</p>
					)}
				</div>
				<CircleButton icon={X} onClick={onClose} title={t("sources.closeItem")} />
			</div>
			{item && (
				<div ref={scrollRef} className="min-h-0 flex-1 overflow-y-auto">
					<div className="space-y-5 px-5 py-4">
						{item.quarantined && (
							<p role="note" className="text-ink-dull border-status-error/30 rounded-lg border p-3 text-xs">
								{t("sources.quarantinedHint")}
							</p>
						)}
						<dl className="text-ink-faint grid grid-cols-[auto_1fr] gap-x-4 gap-y-1 text-xs">
							{item.date && (
								<>
									<dt>{t("sources.itemDate")}</dt>
									<dd className="text-ink-dull">{formatDateTime(item.date)}</dd>
								</>
							)}
							<dt>{t("sources.itemExternalId")}</dt>
							<dd className="text-ink-dull break-all font-mono">{item.external_id}</dd>
							{relatedCount.count > 0 && (
								<>
									<dt>{t("sources.related.title")}</dt>
									<dd>
										{/* The items sit below a text that can be thousands of lines long. */}
										<button
											type="button"
											onClick={() => relatedRef.current?.scrollIntoView()}
											className="text-link hover:text-link/80 transition-colors"
										>
											{t("ui.itemCount", {
												count: relatedCount.count,
												formattedCount: relatedCount.capped
													? t("sources.related.capped", {
															formattedCount: relatedCount.count.toLocaleString(uiLocale()),
														})
													: relatedCount.count.toLocaleString(uiLocale()),
											})}
										</button>
									</dd>
								</>
							)}
						</dl>
						{parents.map(section)}
						<div>
							{shown ? (
								<p className="text-ink whitespace-pre-wrap break-words text-sm leading-relaxed">{shown}</p>
							) : (
								<p className="text-ink-faint text-sm">{t("sources.itemNoText")}</p>
							)}
							{shown.length < text.length && (
								<p className="text-ink-faint mt-3 text-xs">
									{t("sources.itemTextCut", { count: ITEM_TEXT_LIMIT })}
								</p>
							)}
						</div>
						{others.length > 0 && (
							<div ref={relatedRef} className="border-app-line/30 space-y-5 border-t pt-4">
								{others.map(section)}
							</div>
						)}
						{related.error && (
							<LoadFailed error={related.error} onRetry={() => void related.refetch()} />
						)}
					</div>
				</div>
			)}
		</aside>
	);
}
