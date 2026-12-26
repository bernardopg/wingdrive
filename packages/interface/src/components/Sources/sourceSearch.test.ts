import { describe, expect, test } from "bun:test";
import type { SearchedSource, SourceSearchHit } from "@wingdrive/ts-client";
import { countMatches, groupHitsBySource, hasSearchableWord, incompleteSources, sourceItemLink, splitSnippet } from "./sourceSearch";

function hit(id: string, sourceId: string, sourceName = sourceId): SourceSearchHit {
	return {
		id,
		external_id: `ext-${id}`,
		title: `Title ${id}`,
		subtitle: null,
		preview: null,
		snippet: null,
		date: null,
		source_id: sourceId,
		source_name: sourceName,
		adapter_id: "obsidian",
		data_type: "note",
		flagged: false,
	};
}

function searched(id: string, match_count: number, overrides: Partial<SearchedSource> = {}, stale = false): SearchedSource {
	return {
		source: {
			id,
			name: id.toUpperCase(),
			data_type: "note",
			adapter_id: "obsidian",
			item_count: match_count,
			last_synced: null,
			status: stale ? "error" : "idle",
			stale,
		},
		match_count,
		pending_count: 0,
		failed: false,
		...overrides,
	};
}

describe("splitSnippet", () => {
	test("marks the matched terms and drops the markers", () => {
		expect(splitSnippet("…plan the \u0002harness\u0003 for \u0002harness\u0003 work…")).toEqual([
			{ text: "…plan the ", match: false },
			{ text: "harness", match: true },
			{ text: " for ", match: false },
			{ text: "harness", match: true },
			{ text: " work…", match: false },
		]);
	});

	test("keeps text without markers whole", () => {
		expect(splitSnippet("plain")).toEqual([{ text: "plain", match: false }]);
		expect(splitSnippet("")).toEqual([]);
	});
});

describe("groupHitsBySource", () => {
	const found = {
		hits: [hit("1", "b"), hit("2", "a"), hit("3", "b"), hit("4", "b")],
		sources: [searched("a", 1), searched("b", 9), searched("c", 2), searched("d", 0)],
	};

	test("keeps rank order, caps each source and counts every other match", () => {
		const groups = groupHitsBySource(found, 2);
		expect(groups.map((g) => [g.searched.source.id, g.hits.map((h) => h.id), g.hidden])).toEqual([
			["b", ["1", "3"], 7],
			["a", ["2"], 0],
			["c", [], 2],
		]);
		expect(countMatches(found)).toBe(12);
	});

	test("an empty search has no groups", () => {
		expect(groupHitsBySource({ hits: [], sources: [] }, 5)).toEqual([]);
		expect(countMatches({ hits: [], sources: [] })).toBe(0);
	});
});

test("only a source without a match that may lack items is incomplete", () => {
	const sources = [
		searched("fresh", 0),
		searched("stale", 0, {}, true),
		searched("shown", 1, {}, true),
		searched("broken", 0, { failed: true }),
	];
	expect(incompleteSources({ hits: [], sources }).map((s) => s.source.id)).toEqual(["stale", "broken"]);
});

describe("sourceItemLink", () => {
	test("opens the source searched, with the item selected", () => {
		expect(sourceItemLink("s 1", "weekly review", "item/2")).toBe(
			"/sources/s%201?q=weekly+review&item=item%2F2",
		);
		expect(sourceItemLink("s1", "  ")).toBe("/sources/s1");
	});
});

describe("hasSearchableWord", () => {
	test("needs a letter or a digit", () => {
		expect(hasSearchableWord("ação")).toBe(true);
		expect(hasSearchableWord("42")).toBe(true);
		expect(hasSearchableWord(" -*\"() ")).toBe(false);
	});
});
