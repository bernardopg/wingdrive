import { act } from "react";
import { describe, expect, test } from "bun:test";
import type { Wing, WingItem, WingLayout } from "@wingdrive/ts-client";
import { alert, changeAppState, removeAppStateListener, router, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, mutate, queries, queryNormalized, refetch, settleAction } from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";
import { file, physical } from "../../__fixtures__/files";

registerScreenTest();

const { BrowseScreen } = await import("./BrowseScreen");
const now = "2026-11-29T00:00:00Z";
const wing: Wing = {
	id: "field", name: "Field work", color: "#3B82F6", icon: "Planet", order: 0,
	created_at: now, updated_at: now,
};
const pinned: WingItem = {
	id: "pinned", wing_id: wing.id, group_id: null, order: 0, item_type: "Favorites", created_at: now,
};

function showWing(wing_items: WingItem[] = [], groups: WingLayout["groups"] = []) {
	queries.set("wings.list", { data: { wings: [wing] } });
	queries.set("wings.get_layout", { data: {
		id: wing.id,
		wing,
		wing_items,
		groups,
	} satisfies WingLayout });
	return screen.render(<BrowseScreen />);
}

function group(group_type: WingLayout["groups"][number]["group"]["group_type"], name: string) {
	return { id: name, name, group_type, wing_id: wing.id, is_collapsed: false, order: 0, created_at: now };
}

describe("Browse screen", () => {
	test("opens Favorites and Trash using the chosen wing and opens library search", async () => {
		await showWing([pinned, { ...pinned, id: "overview", item_type: "Overview" }]);
		expect(queryNormalized).toHaveBeenCalledWith(expect.objectContaining({
			query: "wings.get_layout", input: { wing_id: wing.id }, resourceId: wing.id, enabled: true,
		}));
		expect(screen.text()).toContain(wing.name);
		expect(screen.text()).not.toContain("Overview");
		await screen.press("Favorites");
		expect(router.push).toHaveBeenLastCalledWith(expect.objectContaining({
			pathname: "/explorer", params: expect.objectContaining({ type: "view", view: "favorites" }),
		}));
		await screen.press("Trash");
		expect(router.push).toHaveBeenLastCalledWith("/trash");
		await screen.press("Search library");
		expect(router.push).toHaveBeenLastCalledWith("/search");
	});

	test("expands a synced group and opens its folder, Recents and tag shortcuts", async () => {
		const shortcuts = { ...group("QuickAccess", "Shortcuts"), is_collapsed: true };
		const folder = physical("/Documents/Notes");
		const items: WingItem[] = [
			{ ...pinned, id: "folder", item_type: { Path: { wing_path: folder } } },
			{ ...pinned, id: "recent", item_type: "Recents" },
			{ ...pinned, id: "tag", item_type: { Tag: { tag_id: "work" } }, resolved_file: file({ name: "Work" }) },
			{ ...pinned, id: "overview", item_type: "Overview" },
		];
		await showWing([], [{ group: shortcuts, items }]);
		expect(screen.text()).not.toContain("Recents");
		await screen.press("Shortcuts");
		expect(screen.text()).not.toContain("Overview");
		await screen.press("Notes");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/explorer", params: { type: "path", path: JSON.stringify(folder) } });
		await screen.press("Recents");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/explorer", params: { type: "view", view: "recents" } });
		await screen.press("Work");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/explorer", params: { type: "view", view: "tag", id: "work" } });
		await screen.press("Shortcuts");
		expect(screen.text()).not.toContain("Recents");
	});

	test("opens the indexed location and confirms removal by its location ID", async () => {
		const path = physical("/Photos", "laptop");
		queries.set("locations.list", { data: { locations: [
			{ id: "photos", name: "Photos", wing_path: path },
			{ id: "unknown", name: null, wing_path: physical("/Other", "unknown") },
		] } });
		queries.set("devices.list", { data: [{ id: "desktop", slug: "laptop", name: "Laptop" }] });
		await showWing([], [{ group: group("Locations", "Locations"), items: [] }]);
		expect(screen.button("Photos").textContent).toContain("Laptop");
		expect(screen.button("Unnamed").textContent).toContain("Unknown device");
		await screen.press("Photos");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/explorer", params: { type: "path", path: JSON.stringify(path) } });
		await screen.longPress("Photos");
		expect(alert).toHaveBeenLastCalledWith("Remove location?", expect.stringContaining("The files stay where they are"), expect.any(Array));
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Remove");
		expect(mutate).toHaveBeenLastCalledWith("locations.remove", { location_id: "photos" }, undefined);
		await settleAction("locations.remove", undefined, new Error("Location is busy"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Location is busy");
	});

	test("opens a volume on its owning device with its display name", async () => {
		queries.set("volumes.list", { data: { volumes: [
			{ id: "photos", name: "Disk 1", display_name: "Photo Disk", mount_point: "/media/1", device_id: "desktop", is_tracked: true },
			{ id: "backup", name: "Backup", mount_point: "/media/2", device_id: "unavailable", is_tracked: false },
		] } });
		queries.set("devices.list", { data: [{ id: "desktop", slug: "laptop" }] });
		await showWing([], [{ group: group("Volumes", "Volumes"), items: [] }]);
		expect(screen.button("Photo Disk").textContent).toContain("Tracked");
		expect(screen.button("Backup").textContent).toContain("Not tracked");
		await screen.press("Backup");
		expect(router.push).not.toHaveBeenCalled();
		await screen.press("Photo Disk");
		expect(router.push).toHaveBeenCalledWith({
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify(physical("/media/1", "laptop")), title: "Photo Disk" },
		});
	});

	test.each([
		["Locations", "locations.list"],
		["Volumes", "volumes.list"],
	] as const)("shows a retry when the %s group cannot load", async (type, method) => {
		await showWing([], [{ group: group(type, type), items: [] }]);
		expect(screen.text()).not.toContain(type);
		queries.set(method, { error: new Error(`Could not load ${type}`) });
		await screen.render(<BrowseScreen />);
		expect(screen.text()).toContain(`Could not load ${type}`);
		await screen.press("Retry");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("offers a distinct retry when a wing layout fails", async () => {
		await showWing();
		expect(screen.text()).toContain("This Wing is empty");
		queries.set("wings.get_layout", { error: new Error("Wing unavailable") });
		await screen.render(<BrowseScreen />);
		expect(screen.text()).toContain("Wing unavailable");
		await screen.press("Retry");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("asks for a nonblank name and reports a rejected create", async () => {
		await showWing();
		await screen.press("Create New Wing");
		await screen.enter("", "   ");
		await screen.press("Save");
		expect(mutate).not.toHaveBeenCalled();
		await screen.enter("", "  Receipts  ");
		await screen.press("Save");
		expect(mutate).toHaveBeenLastCalledWith("wings.create", {
			name: "Receipts", icon: "Planet", color: "#F97316",
		}, expect.any(Object));
		await settleAction("wings.create", undefined, new Error("Name already in use"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Name already in use");
	});

	test("rechecks storage permission on focus and removes its listener on unmount", async () => {
		nativeModule.hasAllFilesAccess.mockReturnValue(false);
		await showWing();
		await screen.press("Open settings");
		expect(nativeModule.openAllFilesAccessSettings).toHaveBeenCalledTimes(1);
		nativeModule.hasAllFilesAccess.mockReturnValue(true);
		await changeAppState("background");
		expect(screen.text()).toContain("Allow access to files");
		await changeAppState("active");
		expect(screen.text()).not.toContain("Allow access to files");
		await screen.unmount();
		expect(removeAppStateListener).toHaveBeenCalledTimes(1);
		nativeModule.hasAllFilesAccess.mockClear();
		await act(async () => changeAppState("active"));
		expect(nativeModule.hasAllFilesAccess).not.toHaveBeenCalled();
	});
});
