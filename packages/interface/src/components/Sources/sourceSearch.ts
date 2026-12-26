import type { SearchedSource, SearchSourcesOutput, SourceSearchHit } from "@wingdrive/ts-client";

/** U+0002 and U+0003 wrap each matched term in a hit's snippet (see `sources.search`). */
const MATCH_START = "\u0002";
const MATCH_END = "\u0003";

export interface SnippetPart {
	text: string;
	match: boolean;
}

/** Splits a hit's snippet into plain text and matched terms, dropping the markers. */
export function splitSnippet(snippet: string): SnippetPart[] {
	const parts: SnippetPart[] = [];
	let match = false;
	let text = "";
	for (const char of snippet) {
		if (char === MATCH_START || char === MATCH_END) {
			if (text) parts.push({ text, match });
			text = "";
			match = char === MATCH_START;
		} else {
			text += char;
		}
	}
	if (text) parts.push({ text, match });
	return parts;
}

/** Hits of one source, in the order the search ranked them. */
export interface SourceHitGroup {
	searched: SearchedSource;
	hits: SourceSearchHit[];
	/** Matches of this source left out of `hits`, by the per-source cap or the search's limit. */
	hidden: number;
}

/**
 * Groups hits by source. Sources keep the rank of their best hit, so the source with the best
 * match comes first, and each shows at most `perSource` hits. A source whose matches all fell
 * past the search's limit comes last, with its count only.
 */
export function groupHitsBySource(
	{ hits, sources }: SearchSourcesOutput,
	perSource: number,
): SourceHitGroup[] {
	const best = (searched: SearchedSource) => {
		const index = hits.findIndex((hit) => hit.source_id === searched.source.id);
		return index < 0 ? hits.length : index;
	};
	return sources
		.filter((searched) => searched.match_count > 0)
		.sort((a, b) => best(a) - best(b))
		.map((searched) => {
			const shown = hits
				.filter((hit) => hit.source_id === searched.source.id)
				.slice(0, perSource);
			return { searched, hits: shown, hidden: searched.match_count - shown.length };
		});
}

/** Items that match in every searched source, shown or not. */
export function countMatches({ sources }: SearchSourcesOutput): number {
	return sources.reduce((sum, searched) => sum + searched.match_count, 0);
}

/** Sources without a match that may have one the search cannot know about. */
export function incompleteSources({ sources }: SearchSourcesOutput): SearchedSource[] {
	return sources.filter(
		(searched) => searched.match_count === 0 && (searched.failed || searched.source.stale),
	);
}

/** Where a source opens with `query` searched and, when given, one item selected. */
export function sourceItemLink(sourceId: string, query: string, itemId?: string): string {
	const params = new URLSearchParams();
	if (query.trim()) params.set("q", query);
	if (itemId) params.set("item", itemId);
	const search = params.toString();
	return `/sources/${encodeURIComponent(sourceId)}${search ? `?${search}` : ""}`;
}

/** Whether `query` has a word the source index can match; punctuation alone matches nothing. */
export function hasSearchableWord(query: string): boolean {
	return /[\p{L}\p{N}]/u.test(query);
}
