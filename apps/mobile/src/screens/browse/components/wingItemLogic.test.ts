import { describe, expect, test } from "bun:test";
import type { ItemType, WingPath } from "@wingdrive/ts-client";
import { getItemLabel, getItemNavigation, isRawLocation } from "./wingItemLogic";

const path = { Physical: { device_slug: "moto-g7", path: "/DCIM/Camera" } } satisfies WingPath;
const location = { Location: { location_id: "camera" } } satisfies ItemType;
const volume = { Volume: { volume_id: "internal" } } satisfies ItemType;
const tag = { Tag: { tag_id: "favorite" } } satisfies ItemType;
const pinnedPath = { Path: { wing_path: path } } satisfies ItemType;

describe("wing item navigation", () => {
	test("opens built-in library views and preserves a tag ID", () => {
		expect(getItemNavigation("Overview")).toEqual({ pathname: "/" });
		expect(getItemNavigation("Recents")).toEqual({
			pathname: "/explorer",
			params: { type: "view", view: "recents" },
		});
		expect(getItemNavigation("Favorites")).toEqual({
			pathname: "/explorer",
			params: { type: "view", view: "favorites" },
		});
		expect(getItemNavigation(tag)).toEqual({
			pathname: "/explorer",
			params: { type: "view", view: "tag", id: "favorite" },
		});
	});

	test("opens resolved locations and pinned paths with the full WingPath", () => {
		const route = {
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify(path) },
		};
		expect(getItemNavigation(location, path)).toEqual(route);
		expect(getItemNavigation(pinnedPath)).toEqual(route);
		expect(getItemNavigation(location)).toBeNull();
	});

	test("has no route for items handled elsewhere or unsupported on mobile", () => {
		expect(getItemNavigation(volume)).toBeNull();
		expect(getItemNavigation("FileKinds")).toBeNull();
		expect(getItemNavigation("Sources")).toBeNull();
	});
});

describe("wing item labels", () => {
	test("labels built-in items without relying on resolved files", () => {
		expect(getItemLabel("Overview")).toBe("Overview");
		expect(getItemLabel("Recents")).toBe("Recents");
		expect(getItemLabel("Favorites")).toBe("Favorites");
		expect(getItemLabel("FileKinds")).toBe("File Kinds");
		expect(getItemLabel("Sources")).toBe("Unknown");
	});

	test("uses a resolved name ahead of the fallback for an item", () => {
		expect(getItemLabel(location, { name: "Camera roll" })).toBe("Camera roll");
		expect(getItemLabel(location)).toBe("Unnamed Location");
		expect(getItemLabel(volume)).toBe("Unnamed Volume");
		expect(getItemLabel(tag)).toBe("Unnamed Tag");
		expect(getItemLabel(pinnedPath, { name: "Recent photos" })).toBe("Recent photos");
		expect(getItemLabel(pinnedPath)).toBe("Camera");
		expect(getItemLabel({ Path: { wing_path: { Content: { content_id: "photo" } } } })).toBe("Path");
	});

	test("recognizes a legacy location by its name and path fields", () => {
		expect(isRawLocation({ name: "Camera", wing_path: path })).toBe(true);
		expect(isRawLocation({ name: "Camera", wing_path: path, item_type: location })).toBe(false);
		expect(isRawLocation({ name: "Camera" })).toBe(false);
	});
});
