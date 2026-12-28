import { act } from "react";
import { afterEach, beforeEach, describe, expect, spyOn, test } from "bun:test";
import type { Device, File, Location, WingPath } from "@wingdrive/ts-client";
import { alert, router, screen, screenQueryClient, setRouteParams } from "../../__fixtures__/screenTest";
import { registerScreenTest, jobsHook, mutate, mutateAsync, queries, queryNormalized, refetch, settleAction } from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";
import { file, physical } from "../../__fixtures__/files";
import { useFileClipboard } from "../../stores/fileClipboard";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();

const { ExplorerScreen } = await import("./ExplorerScreen");

const documents = physical("/Documents");
const report = file();
const albums = file({
	id: "albums", kind: "Directory", name: "Albums", extension: null,
	wing_path: physical("/Documents/Albums"), size: 4096,
});
const phone = {
	id: "phone-id", slug: "phone", name: "Test phone", is_current: true,
} satisfies Partial<Device>;
const desktop = {
	id: "desktop-id", slug: "desktop", name: "Workstation", is_current: false,
} satisfies Partial<Device>;

function showFolder(path: WingPath) {
	setRouteParams({ type: "path", path: JSON.stringify(path) });
	return screen.render(<ExplorerScreen />);
}

beforeEach(() => {
	useFileClipboard.getState().clear();
	queries.set("devices.list", { data: [phone, desktop] });
	queries.set("files.directory_listing", { data: { files: [report, albums] } });
});

afterEach(() => useFileClipboard.getState().clear());

describe("Explorer screen", () => {
	test("requests the scoped directory, opens an adjacent folder and switches to the grid", async () => {
		await showFolder(documents);
		expect(queryNormalized).toHaveBeenCalledWith(expect.objectContaining({
			query: "files.directory_listing",
			input: { path: documents, limit: null, include_hidden: false, sort_by: "name", folders_first: true },
			pathScope: documents, enabled: true,
		}));
		expect(screen.text()).toContain("report.pdf");
		expect(screen.text()).toContain("2 KB");
		expect(screen.text()).not.toContain("4 KB");
		await screen.press("Albums");
		expect(router.push).toHaveBeenLastCalledWith({
			pathname: "/explorer", params: { type: "path", path: JSON.stringify(albums.wing_path), title: "Albums" },
		});
		await screen.press("⋯");
		await screen.press("Grid View");
		await screen.press("report.pdf");
		expect(nativeModule.openFile).toHaveBeenCalledWith("/Documents/report.pdf");
		await screen.press("Go back");
		expect(router.back).toHaveBeenCalledTimes(1);
	});

	test("shows a directory failure separately from an empty folder and lets the user retry", async () => {
		queries.set("files.directory_listing", { isLoading: true });
		await showFolder(documents);
		expect(document.querySelector('[role="progressbar"]')).not.toBeNull();
		queries.set("files.directory_listing", { error: new Error("Storage unavailable") });
		await showFolder(documents);
		expect(screen.text()).toContain("Storage unavailable");
		expect(screen.text()).not.toContain("No items");
		await screen.press("Retry");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("queries Favorites and uses the selected device's folders for a virtual listing", async () => {
		queries.set("search.files", { data: { files: [report] } });
		setRouteParams({ type: "view", view: "favorites" });
		await screen.render(<ExplorerScreen />);
		expect(queryNormalized).toHaveBeenCalledWith(expect.objectContaining({
			query: "search.files", enabled: true, refetchOnResourceChange: true,
		}));
		expect(queryNormalized).toHaveBeenCalledWith(expect.objectContaining({
			query: "files.directory_listing", enabled: false,
		}));
		expect(screen.text()).toContain("report.pdf");

		const location = { id: "shared", name: "Shared books", wing_path: physical("/books", "desktop") } satisfies Partial<Location>;
		queries.set("locations.list", { data: { locations: [location] } });
		setRouteParams({ type: "view", view: "device", id: desktop.id });
		await screen.render(<ExplorerScreen />);
		await screen.press("Shared books");
		expect(router.push).toHaveBeenLastCalledWith(expect.objectContaining({
			params: expect.objectContaining({ path: JSON.stringify(location.wing_path) }),
		}));
	});

	test("opens and shares local files, reports share failure and excludes remote actions", async () => {
		const remote = file({ id: "remote", name: "remote", wing_path: physical("/remote.pdf", "desktop") });
		queries.set("files.directory_listing", { data: { files: [report, remote] } });
		nativeModule.openFile.mockReturnValueOnce(false);
		nativeModule.shareFile.mockReturnValueOnce(false);
		await showFolder(documents);
		await screen.press("report.pdf");
		expect(alert).toHaveBeenLastCalledWith("No app can open this file", "report.pdf");
		await screen.longPress("report.pdf");
		await screen.press("Share");
		expect(nativeModule.shareFile).toHaveBeenCalledWith("/Documents/report.pdf");
		expect(alert).toHaveBeenLastCalledWith("Could not share this file", "report.pdf");

		await screen.press("remote.pdf");
		expect(alert).toHaveBeenLastCalledWith(
			"remote.pdf",
			"This file is on Workstation. Open it there, or send it to this phone with Wingdrop.",
		);
		await screen.longPress("remote.pdf");
		expect(nativeModule.openFile).toHaveBeenCalledTimes(1);
		expect(screen.text()).not.toContain("Move to Trash");
	});

	test("sends a folder of this phone to a connected device, never something stored elsewhere", async () => {
		queries.set("network.devices.list", { data: { devices: [desktop], total: 1, connected: 1 } });
		mutateAsync.mockResolvedValueOnce({ id: "job" });
		await showFolder(documents);
		await screen.longPress("Albums");
		await screen.press("Send with Wingdrop");
		expect(screen.text()).toContain("Send Albums to");
		await screen.press("Workstation");
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.send", {
			device_id: desktop.id, paths: [{ Physical: { device_slug: "local", path: "/Documents/Albums" } }],
		});
		useWingdropStore.getState().reset();

		const zipped = file({ archive: { archive_path: "/Documents/a.zip", inner_path: "a.txt" } } as unknown as Partial<File>);
		queries.set("files.directory_listing", { data: { files: [zipped] } });
		await showFolder(documents);
		await screen.longPress("report.pdf");
		expect(screen.text()).not.toContain("Send with Wingdrop");
	});

	test("renames with the extension intact and creates a folder at the current path", async () => {
		await showFolder(documents);
		await screen.longPress("report.pdf");
		await screen.press("Rename");
		expect(document.querySelector("input")?.value).toBe("report.pdf");
		await screen.press("Save");
		expect(mutate).not.toHaveBeenCalled();
		await screen.enter("", "  renamed.pdf  ");
		await screen.press("Save");
		expect(mutate).toHaveBeenLastCalledWith("files.rename", {
			target: report.wing_path, new_name: "renamed.pdf",
		}, undefined);
		await settleAction("files.rename", undefined, new Error("File already exists"));
		expect(alert).toHaveBeenLastCalledWith("Error", "File already exists");

		await screen.press("⋯");
		await screen.press("New Folder");
		await screen.enter("", "  Dated notes ");
		await screen.press("Save");
		expect(mutate).toHaveBeenLastCalledWith("files.createFolder", {
			parent: documents, name: "Dated notes",
		}, undefined);
	});

	test("moves only after confirmation and surfaces partial Trash job failures", async () => {
		await showFolder(documents);
		await screen.longPress("Albums");
		await screen.press("Move to Trash");
		expect(mutate).not.toHaveBeenCalled();
		expect(alert.mock.lastCall?.slice(0, 2)).toEqual(["Move to Trash?", "Albums"]);
		await screen.confirmAlert("Move to Trash");
		expect(mutate).toHaveBeenLastCalledWith("files.delete", expect.objectContaining({
			targets: { paths: [albums.wing_path] }, recursive: true, permanent: false,
		}), undefined);
		const invalidate = spyOn(screenQueryClient, "invalidateQueries");
		try {
			jobsHook.mock.lastCall?.[0].onJobCompleted?.("delete-1", "FileDelete", {
				type: "FileDelete", data: { deleted_count: 0, failed_count: 1, total_bytes: 0 },
			});
			expect(invalidate).toHaveBeenCalledWith({ queryKey: ["core", "trash.list"] });
			expect(alert).toHaveBeenLastCalledWith("Error", "Could not move the item to Trash");
			jobsHook.mock.lastCall?.[0].onJobCompleted?.("copy-1", "file_copy", {
				type: "FileCopy", data: { copied_count: 2, failed_count: 1, skipped_count: 0, total_bytes: 4, errors: ["locked.db: permission denied"] },
			});
			expect(alert).toHaveBeenLastCalledWith("Copied: 2. Failed: 1.", "locked.db: permission denied");
			jobsHook.mock.lastCall?.[0].onJobCompleted?.("move-1", "file_copy", {
				type: "FileMove", data: { moved_count: 0, failed_count: 1, total_bytes: 4, errors: ["The copy arrived, but the original stays"] },
			});
			expect(alert).toHaveBeenLastCalledWith("Moved: 0. Failed: 1.", "The copy arrived, but the original stays");
			jobsHook.mock.lastCall?.[0].onJobFailed?.("copy-2", "file_copy", "Job execution failed: um.txt: no space left");
			expect(alert).toHaveBeenLastCalledWith("Error", "um.txt: no space left");
		} finally {
			invalidate.mockRestore();
		}
	});

	test("blocks a remote paste, submits once locally, keeps failed work and clears it on success", async () => {
		await showFolder(documents);
		await screen.longPress("report.pdf");
		await screen.press("Move");
		await showFolder(physical("/elsewhere", "desktop"));
		expect(screen.text()).toContain("Open a folder on this device");
		await screen.press("Paste");
		expect(mutate).not.toHaveBeenCalled();

		const destination = physical("/Download");
		await showFolder(destination);
		const paste = screen.button("Paste");
		await act(async () => { paste.click(); paste.click(); });
		expect(mutate).toHaveBeenCalledTimes(1);
		expect(mutate).toHaveBeenLastCalledWith("files.copy", expect.objectContaining({
			sources: { paths: [report.wing_path] }, destination, move_files: true, on_conflict: "AutoModifyName",
		}), undefined);
		expect(screen.text()).toContain("Pasting…");
		await settleAction("files.copy", undefined, new Error("Storage full"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Storage full");
		await screen.press("Paste");
		await settleAction("files.copy", {});
		expect(screen.text()).not.toContain("Move here");
	});

	test("opens metadata only for indexed files and saves the selected favorite by entry ID", async () => {
		queries.set("locations.list", { data: { locations: [{ wing_path: documents, index_mode: "Deep" }] } });
		queries.set("files.by_id", { data: report });
		queries.set("tags.search", { data: { tags: [] }, isSuccess: true });
		await showFolder(documents);
		await screen.longPress("report.pdf");
		await screen.press("Favorites and tags");
		await screen.press("Add to Favorites");
		expect(mutate).toHaveBeenLastCalledWith("metadata.set_favorite", {
			entry_uuid: report.id, is_favorite: true,
		}, undefined);
		await screen.enter("Search tags", "  invoices ");
		await screen.press("Create tag invoices");
		expect(mutate).toHaveBeenLastCalledWith("tags.create", expect.objectContaining({
			canonical_name: "invoices",
		}), undefined);
		await screen.press("Done");
		expect(screen.text()).not.toContain("Add to Favorites");
	});
});
