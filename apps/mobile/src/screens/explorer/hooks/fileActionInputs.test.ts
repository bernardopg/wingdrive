import { describe, expect, test } from "bun:test";
import type { WingPath } from "@wingdrive/ts-client";
import { canAddLocalLocation, fileDeleteInput, filePasteInput, isIndexedPath, locationInput } from "./fileActionInputs";

const local = (path: string): WingPath => ({ Physical: { device_slug: "moto-g7", path } });
const remote = (path: string): WingPath => ({ Physical: { device_slug: "desktop", path } });
const camera = local("/DCIM");
const photo = local("/DCIM/photo.jpg");
const downloads = local("/Download");

describe("explorer file operation inputs", () => {
	test("requests recursive Trash moves for directories and permanent deletion where Trash is unavailable", () => {
		expect(fileDeleteInput({ kind: "Directory", wing_path: camera }, true)).toEqual({
			targets: { paths: [camera] },
			permanent: false,
			recursive: true,
		});
		expect(fileDeleteInput({ kind: "File", wing_path: photo }, false)).toEqual({
			targets: { paths: [photo] },
			permanent: true,
			recursive: false,
		});
	});

	test("copies or moves without overwriting and retains the clipboard's in-flight token", () => {
		const paths = [photo];
		const copy = filePasteInput({ mode: "copy", paths }, downloads);
		expect(copy).toMatchObject({
			sources: { paths: [photo] },
			destination: downloads,
			move_files: false,
			overwrite: false,
			on_conflict: "AutoModifyName",
			preserve_timestamps: true,
		});
		expect(copy.sources.paths).toBe(paths);
		expect(filePasteInput({ mode: "move", paths }, downloads)).toEqual({ ...copy, move_files: true });
	});

	test("adds a named folder with deep indexing", () => {
		expect(locationInput(downloads, "Downloads")).toEqual({
			path: downloads, name: "Downloads", mode: "Deep", job_policies: null,
		});
	});
});

describe("explorer location eligibility", () => {
	const locations = [
		{ wing_path: local("/DCIM/"), index_mode: "Deep" },
		{ wing_path: local("/Download"), index_mode: "None" },
		{ wing_path: remote("/Documents"), index_mode: "Deep" },
	] as const;

	test("enables metadata for this device's indexed folders only", () => {
		expect(isIndexedPath("/DCIM/photo.jpg", "moto-g7", locations)).toBe(true);
		expect(isIndexedPath("/DCIM2/photo.jpg", "moto-g7", locations)).toBe(false);
		expect(isIndexedPath("/Download/file.txt", "moto-g7", locations)).toBe(false);
		expect(isIndexedPath("/Documents/file.txt", "moto-g7", locations)).toBe(false);
		expect(isIndexedPath("/DCIM/photo.jpg", "moto-g7", undefined)).toBe(false);
	});

	test("rejects remote paths and existing locations, including unindexed locations", () => {
		expect(canAddLocalLocation(camera, "moto-g7", locations)).toBe(false);
		expect(canAddLocalLocation(local("/DCIM/sub"), "moto-g7", locations)).toBe(false);
		expect(canAddLocalLocation(downloads, "moto-g7", locations)).toBe(false);
		expect(canAddLocalLocation(remote("/new"), "moto-g7", locations)).toBe(false);
		expect(canAddLocalLocation(null, "moto-g7", locations)).toBe(false);
		expect(canAddLocalLocation(local("/Documents"), "moto-g7", locations)).toBe(true);
		expect(canAddLocalLocation(downloads, "moto-g7", undefined)).toBe(true);
	});
});
