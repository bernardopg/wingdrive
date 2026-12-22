import { describe, expect, spyOn, test } from "bun:test";
import type { ExtendedJobListItem, TrashEntry } from "@wingdrive/ts-client";
import { alert, router, screen, screenQueryClient } from "../__fixtures__/screenTest";
import { registerScreenTest, jobControls, jobsData, jobsHook, mutate, queries, refetch, searchData, searchHook, settleAction } from "../__fixtures__/screenClient";
import { file, physical } from "../__fixtures__/files";
import { nativeModule } from "../__fixtures__/nativeModule";
import { useSearchStore } from "../screens/explorer/context/SearchContext";

registerScreenTest();

const { default: Search } = await import("../app/search");
const { default: Jobs } = await import("../app/jobs");
const { default: Trash } = await import("../app/(drawer)/trash");

const now = "2026-11-29T00:00:00Z";
const copying: ExtendedJobListItem = {
	id: "copy", name: "copy", status: "running", progress: 0.39, device_id: "phone",
	action_type: null, action_context: null, created_at: now, started_at: now, completed_at: null,
};
const trashed: TrashEntry = {
	id: "trash-1", name: "note.txt", original_path: "/Documents/note.txt", deleted_at: 10, is_dir: false, size: 7,
};

describe("Mobile search route", () => {
	test("starts at two characters, enters a result folder and clears search on leaving", async () => {
		await screen.render(<Search />);
		await screen.enter("Search library", "a");
		expect(searchHook).toHaveBeenLastCalledWith(expect.objectContaining({ query: "a", enabled: false }));
		expect(screen.text()).toContain("Type at least 2 characters to search");
		await screen.enter("Search library", "al");
		expect(searchHook).toHaveBeenLastCalledWith(expect.objectContaining({ scope: "library", query: "al", enabled: true }));
		const directory = file({ id: "albums", kind: "Directory", name: "Albums", extension: null, wing_path: physical("/Albums") });
		searchData.files = [directory];
		await screen.render(<Search />);
		await screen.press("Albums");
		expect(router.push).toHaveBeenLastCalledWith({
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify(directory.wing_path), title: "Albums" },
		});
		expect(useSearchStore.getState().query).toBe("");
		await screen.enter("Search library", "next");
		await screen.unmount();
		expect(useSearchStore.getState().query).toBe("");
	});

	test("a file result opens like in the Explorer and the results stay on screen", async () => {
		queries.set("devices.list", { data: [{ id: "phone", slug: "phone", is_current: true }] });
		const report = file({ id: "report", name: "report", extension: "pdf", wing_path: physical("/Documents/report.pdf") });
		const remote = file({
			id: "remote", name: "plan", extension: "txt", is_local: false,
			wing_path: { Physical: { device_slug: "laptop", path: "/home/user/plan.txt" } },
		});
		await screen.render(<Search />);
		await screen.enter("Search library", "re");
		searchData.files = [report, remote];
		await screen.render(<Search />);

		await screen.press("report.pdf");
		expect(nativeModule.openFile).toHaveBeenCalledWith("/Documents/report.pdf");
		expect(router.push).not.toHaveBeenCalled();
		// Opening a file does not end the search.
		expect(useSearchStore.getState().query).toBe("re");
		expect(screen.text()).toContain("plan.txt");

		// A file on another device has no local path to open.
		nativeModule.openFile.mockClear();
		await screen.press("plan.txt");
		expect(nativeModule.openFile).not.toHaveBeenCalled();
	});

	test("offers only library search when the route has no folder or location context", async () => {
		await screen.render(<Search />);
		await screen.enter("Search library", "notes");
		expect(screen.text()).not.toContain("This Folder");
		expect(screen.text()).not.toContain("Location");
		expect(searchHook).toHaveBeenLastCalledWith(expect.objectContaining({ scope: "library", enabled: true }));
	});

	test("distinguishes pending, no results and a query error", async () => {
		await screen.render(<Search />);
		await screen.enter("Search library", "notes");
		expect(screen.text()).toContain("No results found for notes");
		searchData.isLoading = true;
		await screen.render(<Search />);
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		searchData.isLoading = false;
		searchData.error = new Error("Search service unavailable");
		await screen.render(<Search />);
		expect(screen.text()).toContain("Search service unavailable");
		expect(screen.text()).not.toContain("No results");
	});
});

describe("Mobile jobs route", () => {
	test("filters job history and sends controls only for the right active job", async () => {
		jobsData.jobs = [
			copying,
			{ ...copying, id: "paused", status: "paused", name: "download" },
			{ ...copying, id: "done", status: "completed", name: "finished scan", completed_at: now },
		];
		jobsData.activeJobCount = 2;
		await screen.render(<Jobs />);
		expect(screen.text()).toContain("2 active jobs");
		// The core reports progress from 0 to 1.
		expect(document.querySelector('[aria-label="Copy"]')?.getAttribute("aria-valuenow")).toBe("39");
		expect(screen.text()).not.toContain("Finished scan");
		await screen.press("Pause");
		expect(jobControls.pause).toHaveBeenCalledWith(copying.id);
		await screen.press("Resume");
		expect(jobControls.resume).toHaveBeenCalledWith("paused");
		await screen.press("Cancel");
		expect(jobControls.cancel).toHaveBeenCalledWith(copying.id);
		await screen.press("History");
		expect(screen.text()).toContain("Finished scan");
		expect(screen.text()).not.toContain("Pause");
		await screen.press("All");
		expect(screen.text()).toContain("Resume");
	});

	test("alerts when the core rejects a jobs control", async () => {
		jobsData.jobs = [copying];
		await screen.render(<Jobs />);
		await screen.press("Pause");
		expect(jobControls.pause).toHaveBeenCalledWith(copying.id);
		jobsHook.mock.lastCall?.[0].onJobControlError?.("pause", new Error("Job is unavailable"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Job is unavailable");
		jobsHook.mock.lastCall?.[0].onJobControlError?.("cancel");
		expect(alert).toHaveBeenLastCalledWith("Error", "Could not cancel job");
	});

	test("shows a jobs failure instead of presenting empty history", async () => {
		jobsData.isLoading = true;
		await screen.render(<Jobs />);
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		jobsData.isLoading = false;
		jobsData.error = new Error("Jobs service unavailable");
		await screen.render(<Jobs />);
		expect(screen.text()).toContain("Jobs service unavailable");
		expect(screen.text()).not.toContain("No completed jobs");
	});
});

describe("Mobile Trash route", () => {
	test("restores by trash ID, refreshes dependent queries and reports errors", async () => {
		queries.set("trash.list", { data: { supported: true, items: [trashed] } });
		await screen.render(<Trash />);
		expect(screen.text()).toContain(trashed.original_path);
		await screen.press("Restore");
		expect(mutate).toHaveBeenLastCalledWith("trash.restore", { ids: [trashed.id] }, undefined);
		const invalidate = spyOn(screenQueryClient, "invalidateQueries");
		try {
			await settleAction("trash.restore", undefined, new Error("Destination exists"));
			expect(alert).toHaveBeenLastCalledWith("Error", "Destination exists");
			expect(refetch).toHaveBeenCalledTimes(1);
			expect(invalidate).toHaveBeenCalledWith({ queryKey: ["query:files.directory_listing"] });
			expect(invalidate).toHaveBeenCalledWith({ queryKey: ["query:search.files"] });
		} finally {
			invalidate.mockRestore();
		}
	});

	test("requires confirmation for purging and returns to Browse when opened directly", async () => {
		queries.set("trash.list", { data: { supported: true, items: [trashed] } });
		await screen.render(<Trash />);
		await screen.press("Delete permanently");
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Delete");
		expect(mutate).toHaveBeenLastCalledWith("trash.purge", { ids: [trashed.id] }, undefined);
		router.canGoBack.mockReturnValue(false);
		await screen.press("Go back");
		expect(router.replace).toHaveBeenLastCalledWith("/browse");
	});

	test("distinguishes unsupported Trash from an empty list and lets errors be refreshed", async () => {
		queries.set("trash.list", { data: { supported: false, items: [] } });
		await screen.render(<Trash />);
		expect(screen.text()).toContain("Trash is unavailable on this device");
		queries.set("trash.list", { data: { supported: true, items: [] } });
		await screen.render(<Trash />);
		expect(screen.text()).toContain("Trash is empty");
		queries.set("trash.list", { isError: true });
		await screen.render(<Trash />);
		expect(screen.text()).toContain("Could not load Trash");
		await screen.press("Refresh");
		expect(refetch).toHaveBeenCalledTimes(1);
	});
});
