import type { CreateTagInput, SearchTagsInput, Tag, TagTargets } from "@wingdrive/ts-client";

export function fileTagSearchInput(query: string): SearchTagsInput {
	return {
		query: query.trim(),
		namespace: null,
		tag_type: null,
		include_archived: false,
		limit: 50,
		resolve_ambiguous: false,
		context_tag_ids: null,
	};
}

export function fileTagOptions<T extends Pick<Tag, "id" | "canonical_name">>(
	assigned: readonly T[],
	matches: readonly T[],
	query: string,
	searchSucceeded: boolean,
) {
	// Keep assigned tags visible while the search narrows the remaining options.
	const tags = [...new Map([...assigned, ...matches].map((tag) => [tag.id, tag])).values()];
	const newName = query.trim();
	const canCreate = Boolean(newName) && searchSucceeded && !tags.some(
		(tag) => tag.canonical_name.toLowerCase() === newName.toLowerCase(),
	);
	return { tags, newName, canCreate };
}

export function fileTagCreateInput(name: string, targets: TagTargets): CreateTagInput {
	return {
		canonical_name: name,
		display_name: null,
		formal_name: null,
		abbreviation: null,
		aliases: [],
		namespace: null,
		tag_type: null,
		color: null,
		icon: null,
		description: null,
		is_organizational_anchor: null,
		privacy_level: null,
		search_weight: null,
		attributes: null,
		apply_to: targets,
	};
}
