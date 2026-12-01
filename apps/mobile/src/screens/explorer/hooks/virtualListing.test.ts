import { describe, expect, test } from "bun:test";
import type { Device, Location, Volume, WingPath } from "@wingdrive/ts-client";
import { virtualListing } from "./virtualListing";

type DeviceRow = Pick<Device, "id" | "name" | "slug" | "os" | "hardware_model">;

const phone = { id: "phone", slug: "moto-g7", name: "Moto G7", os: "Android", hardware_model: null } satisfies DeviceRow;
const desktop = { ...phone, id: "desktop", slug: "workstation", name: "Workstation", os: "Linux" } satisfies DeviceRow;
const cameraPath = { Physical: { device_slug: "moto-g7", path: "/storage/emulated/0/DCIM" } } satisfies WingPath;
const camera = { id: "camera", name: "Camera", wing_path: cameraPath } satisfies Pick<Location, "id" | "name" | "wing_path">;
const storage = {
	device_id: "phone",
	fingerprint: "internal",
	mount_point: "/storage/emulated/0",
	name: "Internal storage",
	display_name: "My phone storage",
	total_capacity: 128 * 1024 ** 3,
	volume_type: "Primary",
} satisfies Pick<Volume, "device_id" | "fingerprint" | "mount_point" | "name" | "display_name" | "total_capacity" | "volume_type">;

describe("explorer virtual listing", () => {
	test("shows every library device as a directory at its own root", () => {
		const files = virtualListing({ type: "view", view: "devices" }, [phone, desktop], undefined, undefined);

		expect(files?.map(({ id, kind, name, wing_path }) => ({ id, kind, name, wing_path }))).toEqual([
			{ id: "virtual:device:phone", name: "Moto G7", kind: "Directory", wing_path: { Physical: { device_slug: "moto-g7", path: "/" } } },
			{ id: "virtual:device:desktop", name: "Workstation", kind: "Directory", wing_path: { Physical: { device_slug: "workstation", path: "/" } } },
		]);
		expect(virtualListing({ type: "view", view: "devices" }, undefined, [], [])).toEqual([]);
	});

	test("lists only the selected device's physical folders and volumes, with locations first", () => {
		const shared = { ...camera, id: "shared", wing_path: { Physical: { device_slug: "workstation", path: "/shared" } } };
		const content = { ...camera, id: "content", wing_path: { Content: { content_id: "index" } } };
		const external = { ...storage, device_id: "desktop", fingerprint: "external", mount_point: "/mnt/external" };
		const files = virtualListing(
			{ type: "view", view: "device", id: "phone" },
			[phone, desktop],
			[shared, camera, content],
			[external, storage],
		);

		expect(files).toHaveLength(2);
		expect(files?.[0]).toMatchObject({ id: "virtual:location:camera", name: "Camera", wing_path: cameraPath });
		expect(files?.[1]).toMatchObject({
			id: "virtual:volume:internal",
			name: "My phone storage",
			size: 128 * 1024 ** 3,
			wing_path: { Physical: { device_slug: "moto-g7", path: "/storage/emulated/0" } },
		});
	});

	test("distinguishes a physical listing from an empty or unsupported virtual view", () => {
		expect(virtualListing(undefined, undefined, undefined, undefined)).toBeNull();
		expect(virtualListing({ type: "path", path: JSON.stringify(cameraPath) }, [phone], [camera], [storage])).toBeNull();
		expect(virtualListing({ type: "view", view: "device", id: "unknown" }, [phone], [camera], [storage])).toEqual([]);
		expect(virtualListing({ type: "view", view: "device", id: "phone" }, [phone], undefined, undefined)).toEqual([]);
		expect(virtualListing({ type: "view", view: "device" }, [phone], [camera], [storage])).toEqual([]);
	});
});
