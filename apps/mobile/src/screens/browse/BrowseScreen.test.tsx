import { act } from "react";
import { describe, expect, test } from "bun:test";
import type { Wing, WingItem, WingLayout } from "@wingdrive/ts-client";
import { alert, changeAppState, removeAppStateListener, router, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, mutate, queries, queryNormalized, refetch, settleAction } from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";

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

function showWing(wing_items: WingItem[] = []) {
	queries.set("wings.list", { data: { wings: [wing] } });
	queries.set("wings.get_layout", { data: {
		id: wing.id,
		wing,
		wing_items,
		groups: [],
	} satisfies WingLayout });
	return screen.render(<BrowseScreen />);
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
