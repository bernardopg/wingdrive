import { afterEach, describe, expect, test } from "bun:test";
import { useSearchStore } from "../screens/explorer/context/SearchContext";
import { useExplorerStore } from "./explorer";
import { useVolumeIndexingStore } from "./volumeIndexingStore";

afterEach(() => {
	useExplorerStore.setState(useExplorerStore.getInitialState(), true);
	useSearchStore.setState(useSearchStore.getInitialState(), true);
	useVolumeIndexingStore.setState(useVolumeIndexingStore.getInitialState(), true);
});

describe("explorer state", () => {
	test("toggles selection mode with the first and last selected files", () => {
		const actions = useExplorerStore.getState();
		actions.toggleItem("first");
		const firstSelection = useExplorerStore.getState().selectedItems;
		expect(firstSelection).toEqual(new Set(["first"]));
		expect(useExplorerStore.getState().isSelectionMode).toBe(true);

		actions.toggleItem("second");
		actions.toggleItem("first");
		expect(firstSelection).toEqual(new Set(["first"]));
		expect(useExplorerStore.getState().selectedItems).toEqual(new Set(["second"]));
		expect(useExplorerStore.getState().isSelectionMode).toBe(true);

		actions.toggleItem("second");
		expect(useExplorerStore.getState().selectedItems.size).toBe(0);
		expect(useExplorerStore.getState().isSelectionMode).toBe(false);
	});

	test("deduplicates explicit selections and clears them on exit", () => {
		const actions = useExplorerStore.getState();
		actions.selectItem("first");
		actions.selectItem("first");
		actions.selectItem("second");
		actions.setSelectionMode(true);
		expect(useExplorerStore.getState()).toMatchObject({
			selectedItems: new Set(["first", "second"]),
			isSelectionMode: true,
		});

		actions.deselectItem("first");
		actions.deselectItem("missing");
		expect(useExplorerStore.getState().selectedItems).toEqual(new Set(["second"]));
		actions.setSelectionMode(false);
		expect(useExplorerStore.getState().selectedItems.size).toBe(0);

		actions.toggleItem("third");
		actions.clearSelection();
		expect(useExplorerStore.getState()).toMatchObject({
			selectedItems: new Set(),
			isSelectionMode: false,
		});
	});

	test("keeps the layout and sort preferences when leaving a location", () => {
		const actions = useExplorerStore.getState();
		actions.setLayoutMode("list");
		actions.setGridColumns(5);
		actions.setSortBy("date_modified");
		actions.setSortOrder("desc");
		actions.setCurrentLocation("camera");
		actions.setCurrentPath("/storage/emulated/0/DCIM");
		expect(useExplorerStore.getState()).toMatchObject({
			currentPath: "/storage/emulated/0/DCIM",
			currentLocationId: "camera",
		});

		actions.setCurrentLocation(null);
		actions.setCurrentPath("/");
		expect(useExplorerStore.getState()).toMatchObject({
			currentLocationId: null,
			currentPath: "/",
			layoutMode: "list",
			gridColumns: 5,
			sortBy: "date_modified",
			sortOrder: "desc",
		});
	});
});

describe("explorer search state", () => {
	test("can refine a folder search and clears its query and filters on exit", () => {
		const actions = useSearchStore.getState();
		actions.enterSearchMode("photo", "folder");
		actions.setSearchQuery("photo 2026");
		actions.setSearchScope("location");
		actions.setSearchFilters({ fileTypes: ["jpg"], sizeMin: 1024 });
		expect(useSearchStore.getState()).toMatchObject({
			isSearchMode: true,
			query: "photo 2026",
			scope: "location",
			filters: { fileTypes: ["jpg"], sizeMin: 1024 },
		});

		actions.exitSearchMode();
		expect(useSearchStore.getState()).toMatchObject({
			isSearchMode: false,
			query: "",
			filters: {},
		});
		actions.enterSearchMode("invoice");
		expect(useSearchStore.getState().scope).toBe("library");
	});

	test("clearing the query exits search mode without reopening on a query update", () => {
		const actions = useSearchStore.getState();
		actions.enterSearchMode("notes");
		actions.setSearchQuery("");
		expect(useSearchStore.getState()).toMatchObject({ isSearchMode: false, query: "" });

		actions.setSearchQuery("draft");
		expect(useSearchStore.getState()).toMatchObject({ isSearchMode: false, query: "draft" });
	});
});

describe("volume indexing state", () => {
	test("replaces a volume job and clears it without changing other volumes", () => {
		const actions = useVolumeIndexingStore.getState();
		expect(actions.getJobId("internal")).toBeUndefined();

		actions.setVolumeJob("internal", "first");
		actions.setVolumeJob("sd-card", "second");
		const original = useVolumeIndexingStore.getState().volumeToJob;
		actions.setVolumeJob("internal", "retry");
		expect(actions.getJobId("internal")).toBe("retry");
		expect(original.get("internal")).toBe("first");

		actions.clearVolumeJob("missing");
		actions.clearVolumeJob("internal");
		expect(actions.getJobId("internal")).toBeUndefined();
		expect(actions.getJobId("sd-card")).toBe("second");
	});
});
