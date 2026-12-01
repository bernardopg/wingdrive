import { describe, expect, test } from "bun:test";
import type { WingPath } from "@wingdrive/ts-client";
import { explorerParams, explorerPath, explorerPathHref, explorerTitle } from "./explorerRoute";

const path = {
	Physical: { device_slug: "moto-g7", path: "/storage/emulated/0/Fotos #1/" },
} satisfies WingPath;
const devices = [{ id: "phone", slug: "moto-g7", name: "Moto G7" }];

describe("explorer route", () => {
	test("round trips a physical path and preserves the title passed by its caller", () => {
		const href = explorerPathHref(path, "Camera");
		expect(href).toEqual({
			pathname: "/explorer",
			params: { type: "path", title: "Camera", path: JSON.stringify(path) },
		});
		const params = explorerParams({ type: "path", path: JSON.stringify(path) });
		expect(explorerPath(params)).toEqual(path);
		expect(explorerTitle(params, "Camera", devices)).toBe("Camera");
		expect(explorerTitle(params, undefined, devices)).toBe("Fotos #1");
	});

	test("uses the device name for its root, with a fallback for unknown devices", () => {
		const root = explorerParams({
			type: "path",
			path: JSON.stringify({ Physical: { ...path.Physical, path: "/" } } satisfies WingPath),
		});
		expect(explorerTitle(root, undefined, devices)).toBe("Moto G7");
		expect(explorerTitle(root, undefined, [])).toBe("Root");
	});

	test("labels library views and resolves device views by ID", () => {
		expect(explorerTitle(explorerParams({ type: "view", view: "devices" }), undefined, devices)).toBe("Devices");
		expect(explorerTitle(explorerParams({ type: "view", view: "recents" }), undefined, devices)).toBe("Recents");
		expect(explorerTitle(explorerParams({ type: "view", view: "favorites" }), undefined, devices)).toBe("Favorites");

		const params = explorerParams({ type: "view", view: "device", id: "phone" });
		expect(explorerTitle(params, undefined, devices)).toBe("Moto G7");
		expect(explorerTitle(params, undefined, undefined)).toBe("Device");
		expect(explorerPath(params)).toBeNull();
	});

	test("falls back when parameters are missing or the path cannot provide a title", () => {
		expect(explorerParams({ type: "path", view: "recents" })).toBeUndefined();
		expect(explorerParams({ type: "view", path: JSON.stringify(path) })).toBeUndefined();
		expect(explorerParams({ type: "unknown" })).toBeUndefined();
		expect(explorerPath({ type: "path", path: "broken" })).toBeNull();
		for (const path of ["broken", "42", "null", '{"Physical":{}}', '{"Content":{"content_id":"photo"}}']) {
			expect(explorerTitle({ type: "path", path }, undefined, devices)).toBe("Explorer");
		}
		expect(explorerTitle(undefined, undefined, undefined)).toBe("Explorer");
	});
});
