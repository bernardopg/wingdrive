import { LocalizedText as Text } from "../i18n/LocalizedText";
import { ScrollView, Text as NativeText, View } from "react-native";
import type { SearchedSource, SearchSourcesOutput, SourceSearchHit } from "@wingdrive/ts-client";
import { useTranslation } from "react-i18next";
import { relativeDate } from "../screens/explorer/fileLogic";

/** How current a source is, as a catalog key and the date it takes. */
function freshness({ source, failed }: SearchedSource): { key: string; since?: string | null } {
	if (failed) return { key: "Could not search this source" };
	if (source.status === "syncing") return { key: "Syncing now" };
	if (!source.stale) return { key: "Updated: {{when}}", since: source.last_synced };
	return source.last_synced
		? { key: "Last sync failed. Last good sync: {{when}}", since: source.last_synced }
		: { key: "No successful sync yet" };
}

function Hit({ hit }: { hit: SourceSearchHit }) {
	// U+0002 and U+0003 wrap the matched words (see `sources.search`).
	const text = (hit.snippet ?? hit.preview)?.replaceAll("\u0002", "").replaceAll("\u0003", "");
	return (
		<View className="px-4 py-2">
			<NativeText className="text-ink" numberOfLines={1}>{hit.title}</NativeText>
			{!!text && (
				<NativeText className="text-ink-faint text-xs mt-0.5" numberOfLines={2}>{text}</NativeText>
			)}
		</View>
	);
}

/**
 * Items of the library's sources that match the search, above the files. A source that could not
 * refresh is shown even without a match, because it may lack the item a person looks for.
 */
export function SourceSearchResults({ found }: { found: SearchSourcesOutput }) {
	const { t } = useTranslation("common");
	const shown = found.sources.filter(
		(searched) => searched.match_count > 0 || searched.failed || searched.source.stale,
	);
	if (shown.length === 0) return null;

	return (
		<ScrollView style={{ flexGrow: 0, maxHeight: "45%" }} className="border-b border-app-line">
			<Text className="text-ink-dull text-xs font-medium px-4 pt-3">In your sources</Text>
			{shown.map((searched) => {
				const { source, match_count, pending_count } = searched;
				const { key, since } = freshness(searched);
				const when = relativeDate(since ?? null);
				const stale = searched.failed || source.stale;
				return (
					<View key={source.id} className="py-2">
						<View className="flex-row items-baseline gap-2 px-4">
							{/* User data, never looked up in the catalog */}
							<NativeText className="text-ink font-medium flex-1" numberOfLines={1}>{source.name}</NativeText>
							<NativeText className="text-ink-faint text-xs">
								{t("Matches: {{count}}", { count: match_count })}
							</NativeText>
						</View>
						<NativeText className={`px-4 text-xs ${stale ? "text-status-warning" : "text-ink-faint"}`}>
							{t(key, { when: when ? t(when.key, { count: when.count }) : "" })}
						</NativeText>
						{pending_count > 0 && (
							<NativeText className="px-4 text-xs text-ink-faint">
								{t("Items not searchable yet: {{count}}", { count: pending_count })}
							</NativeText>
						)}
						{found.hits
							.filter((hit) => hit.source_id === source.id)
							.map((hit) => <Hit key={hit.id} hit={hit} />)}
					</View>
				);
			})}
		</ScrollView>
	);
}
