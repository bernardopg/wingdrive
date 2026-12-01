import { describe, expect, test } from "bun:test";
import type { Tag, TagTargets } from "@wingdrive/ts-client";
import { fileTagCreateInput, fileTagOptions, fileTagSearchInput } from "./fileTags";

type TagOption = Pick<Tag, "id" | "canonical_name" | "display_name">;

describe("file metadata tag options", () => {
	const travel: TagOption = { id: "travel", canonical_name: "travel", display_name: null };
	const family: TagOption = { id: "family", canonical_name: "family", display_name: null };
	const school: TagOption = { id: "school", canonical_name: "school", display_name: "School" };

	test("keeps assigned tags first and deduplicates repeated search results by ID", () => {
		const updatedTravel = { ...travel, display_name: "Travel" };
		const options = fileTagOptions([travel, family], [school, updatedTravel], " school ", true);
		expect(options).toEqual({ tags: [updatedTravel, family, school], newName: "school", canCreate: false });
	});

	test("offers creation after a successful search with no matching canonical name", () => {
		expect(fileTagOptions([travel], [], " TRAVEL ", true).canCreate).toBe(false);
		expect(fileTagOptions([], [school], "School", true).canCreate).toBe(false);
		expect(fileTagOptions([], [], "holiday", false).canCreate).toBe(false);
		expect(fileTagOptions([], [], "  ", true).canCreate).toBe(false);
		expect(fileTagOptions([travel], [school], " holiday ", true)).toMatchObject({
			newName: "holiday",
			canCreate: true,
		});
	});

	test("scopes tag search to active tags and applies newly created tags to the selected entry", () => {
		expect(fileTagSearchInput(" holiday ")).toMatchObject({
			query: "holiday", include_archived: false, limit: 50, resolve_ambiguous: false,
		});

		const targets = { type: "EntryUuid", ids: ["photo-entry"] } satisfies TagTargets;
		expect(fileTagCreateInput("holiday", targets)).toMatchObject({
			canonical_name: "holiday",
			namespace: null,
			aliases: [],
			apply_to: targets,
		});
	});
});
