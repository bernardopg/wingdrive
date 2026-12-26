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
