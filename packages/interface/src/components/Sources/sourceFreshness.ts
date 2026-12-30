import type { SourceInfo } from "@wingdrive/ts-client";
import { i18n, uiLocale } from "../../i18n";

/** How long ago `iso` was, in the interface language. */
export function formatRelative(iso: string): string {
	const date = new Date(iso);
	const now = new Date();
	const diffMs = now.getTime() - date.getTime();
	const diffMin = Math.floor(diffMs / 60000);
	const diffHr = Math.floor(diffMin / 60);
	const diffDay = Math.floor(diffHr / 24);

	if (diffMin < 1) return i18n.t("dialogs:sources.justNow");
	if (diffMin < 60) return i18n.t("dialogs:sources.minutesAgo", { minutes: diffMin });
	if (diffHr < 24) return i18n.t("dialogs:sources.hoursAgo", { hours: diffHr });
	if (diffDay < 30) return i18n.t("dialogs:sources.daysAgo", { days: diffDay });
	return date.toLocaleDateString(uiLocale());
}

/** How current a source is: when it last synced, or that it may miss changes. */
export function freshnessText(source: Pick<SourceInfo, "last_synced" | "stale" | "status">): string {
	if (source.status === "syncing") return i18n.t("dialogs:sources.syncingNow");
	const when = source.last_synced ? formatRelative(source.last_synced) : null;
	if (!source.stale) return when ? i18n.t("dialogs:sources.updated", { when }) : "";
	if (when) return i18n.t("dialogs:sources.syncFailedSince", { when });
	return i18n.t(source.status === "error" ? "dialogs:sources.noGoodSync" : "dialogs:sources.neverSynced");
}

/**
 * How many items a source holds, which is the length of its list. A source whose first import
 * still runs says how far that is, because "0 items" reads as an empty service.
 */
export function itemCountText(
	source: Pick<SourceInfo, "item_count" | "last_synced" | "progress" | "status">,
): string {
	const count = (key: string, items: number) =>
		i18n.t(key, { count: items, formattedCount: items.toLocaleString(uiLocale()) });
	if (source.last_synced || source.status !== "syncing") {
		return count("dialogs:sources.itemCount", source.item_count);
	}
	const { progress } = source;
	if (progress?.phase === "screening" && progress.total) {
		return i18n.t("dialogs:sources.checking", {
			done: progress.done.toLocaleString(uiLocale()),
			total: progress.total.toLocaleString(uiLocale()),
		});
	}
	return source.item_count > 0
		? count("dialogs:sources.importingCount", source.item_count)
		: i18n.t("dialogs:sources.importing");
}
