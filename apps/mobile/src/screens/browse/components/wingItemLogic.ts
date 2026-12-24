import type { Href } from "expo-router";
import type { File, ItemType, WingItem, WingPath } from "@wingdrive/ts-client";
import { explorerPathHref } from "../../explorer/explorerRoute";

export function isOverviewItem(t: ItemType): t is "Overview" {
	return t === "Overview";
}

export function isRecentsItem(t: ItemType): t is "Recents" {
	return t === "Recents";
}

export function isFavoritesItem(t: ItemType): t is "Favorites" {
	return t === "Favorites";
}

export function isFileKindsItem(t: ItemType): t is "FileKinds" {
	return t === "FileKinds";
}

export function isLocationItem(t: ItemType): t is { Location: { location_id: string } } {
	return typeof t === "object" && "Location" in t;
}

export function isVolumeItem(t: ItemType): t is { Volume: { volume_id: string } } {
	return typeof t === "object" && "Volume" in t;
}

export function isTagItem(t: ItemType): t is { Tag: { tag_id: string } } {
	return typeof t === "object" && "Tag" in t;
}

export function isPathItem(t: ItemType): t is { Path: { wing_path: WingPath } } {
	return typeof t === "object" && "Path" in t;
}

export function isRawLocation(item: WingItem | Record<string, unknown>): boolean {
	return "name" in item && "wing_path" in item && !("item_type" in item);
}

export function getItemLabel(itemType: ItemType, resolvedFile?: Pick<File, "name"> | null): string {
	if (isOverviewItem(itemType)) return "Overview";
	if (isRecentsItem(itemType)) return "Recents";
	if (isFavoritesItem(itemType)) return "Favorites";
	if (isFileKindsItem(itemType)) return "File Kinds";
	if (isLocationItem(itemType)) return resolvedFile?.name || "Unnamed Location";
	if (isVolumeItem(itemType)) return resolvedFile?.name || "Unnamed Volume";
	if (isTagItem(itemType)) return resolvedFile?.name || "Unnamed Tag";
	if (isPathItem(itemType)) {
		if (resolvedFile?.name) return resolvedFile.name;
		const wdPath = itemType.Path.wing_path;
		if (typeof wdPath === "object" && "Physical" in wdPath) {
			const parts = wdPath.Physical.path.split("/");
			return parts[parts.length - 1] || "Path";
		}
		return "Path";
	}
	return "Unknown";
}

export function getItemNavigation(itemType: ItemType, itemWingPath?: WingPath): Href | null {
	if (isOverviewItem(itemType)) {
		return { pathname: "/" };
	}
	if (isRecentsItem(itemType) || isFavoritesItem(itemType)) {
		return {
			pathname: "/explorer",
			params: { type: "view", view: isRecentsItem(itemType) ? "recents" : "favorites" },
		};
	}
	// File Kinds has no mobile screen yet (MOB-007), so it stays hidden.
	if (isFileKindsItem(itemType)) {
		return null;
	}

	if (isLocationItem(itemType)) {
		return itemWingPath ? explorerPathHref(itemWingPath) : null;
	}

	if (isVolumeItem(itemType)) {
		// Volume navigation handled separately
		return null;
	}

	if (isTagItem(itemType)) {
		return {
			pathname: "/explorer",
			params: {
				type: "view",
				view: "tag",
				id: itemType.Tag.tag_id,
			},
		};
	}

	if (isPathItem(itemType)) return explorerPathHref(itemType.Path.wing_path);

	return null;
}

/** Whether the item gets a row here. Volumes have their own group, and some kinds only exist on desktop. */
export function hasRow(item: WingItem): boolean {
	return (
		isRawLocation(item) ||
		(!isVolumeItem(item.item_type) && !!getItemNavigation(item.item_type, item.resolved_file?.wing_path))
	);
}
