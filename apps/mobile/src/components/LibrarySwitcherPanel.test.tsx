import { act } from "react";
import { afterEach, describe, expect, mock, test } from "bun:test";
import type { LibraryInfo } from "@wingdrive/ts-client";
import { alert, screen } from "../__fixtures__/screenTest";
import { registerScreenTest, mutateAsync, queries, refetch, setCurrentLibrary } from "../__fixtures__/screenClient";
import { useSidebarStore } from "../stores/sidebar";

registerScreenTest();

const { LibrarySwitcherPanel } = await import("./LibrarySwitcherPanel");
const close = mock(() => {});
const photos = { id: "photos-id", name: "Photos" } satisfies Partial<LibraryInfo>;
const receipts = { id: "receipts-id", name: "Receipts" } satisfies Partial<LibraryInfo>;

function showLibraries() {
	return screen.render(<LibrarySwitcherPanel isOpen onClose={close} />);
}

afterEach(() => {
	close.mockClear();
	useSidebarStore.getState().setCurrentLibrary(null);
});

describe("Library switcher", () => {
	test("shows the active library, then selects another in the store and core", async () => {
		queries.set("libraries.list", { data: [photos, receipts] });
		useSidebarStore.getState().setCurrentLibrary(photos.id);
		await showLibraries();
		expect(screen.text()).toContain("✓ Currently active");
		expect(screen.text()).toContain(photos.id.slice(0, 8));
		await screen.press("Receipts");
		expect(useSidebarStore.getState().currentLibraryId).toBe(receipts.id);
		expect(setCurrentLibrary).toHaveBeenLastCalledWith(receipts.id);
		expect(close).toHaveBeenCalledTimes(1);
	});

	test("lists libraries by name, whatever order the core answers in", async () => {
		for (const data of [[receipts, photos], [photos, receipts]]) {
			queries.set("libraries.list", { data });
			await showLibraries();
			expect(screen.text().indexOf("Photos")).toBeLessThan(screen.text().indexOf("Receipts"));
		}
	});

	test("reports a failed library list and offers retry", async () => {
		queries.set("libraries.list", { error: new Error("Library list unavailable") });
		await showLibraries();
		expect(screen.text()).toContain("Library list unavailable");
		await screen.press("Retry");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("guards against a repeated create before the first request completes", async () => {
		const result = Promise.withResolvers<{ library_id: string }>();
		mutateAsync.mockReturnValueOnce(result.promise);
		await showLibraries();
		await screen.press("Create New Library");
		await screen.enter("My Photos", "Travel");
		const create = screen.button("Create");
		await act(async () => { create.click(); create.click(); });
		expect(mutateAsync).toHaveBeenCalledTimes(1);
		expect(mutateAsync).toHaveBeenLastCalledWith("libraries.create", { name: "Travel", path: null });
		await act(async () => result.resolve({ library_id: "new-library" }));
		expect(setCurrentLibrary).toHaveBeenCalledWith("new-library");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("preserves a different library chosen while creation is pending", async () => {
		const result = Promise.withResolvers<{ library_id: string }>();
		mutateAsync.mockReturnValueOnce(result.promise);
		queries.set("libraries.list", { data: [photos, receipts] });
		setCurrentLibrary(photos.id);
		await showLibraries();
		await screen.press("Create New Library");
		await screen.enter("My Photos", "Travel");
		await screen.press("Create");
		await screen.press("Receipts");
		await act(async () => result.resolve({ library_id: "created-library" }));

		expect(useSidebarStore.getState().currentLibraryId).toBe(receipts.id);
		expect(setCurrentLibrary).toHaveBeenLastCalledWith(receipts.id);
		expect(refetch).toHaveBeenCalledTimes(1);
		expect(close).toHaveBeenCalledTimes(1);
	});

	test("confirms deletion using the unselected library's ID and keeps the active library", async () => {
		queries.set("libraries.list", { data: [photos, receipts] });
		useSidebarStore.getState().setCurrentLibrary(photos.id);
		await showLibraries();
		await screen.press("Delete Receipts");
		expect(alert.mock.lastCall?.[1]).toContain(receipts.name);
		expect(mutateAsync).not.toHaveBeenCalled();
		await screen.confirmAlert("Delete");
		expect(mutateAsync).toHaveBeenLastCalledWith("libraries.delete", { library_id: receipts.id, delete_data: true });
		expect(refetch).toHaveBeenCalledTimes(1);
		expect(setCurrentLibrary).not.toHaveBeenCalled();
		expect(useSidebarStore.getState().currentLibraryId).toBe(photos.id);
	});

	test("keeps a failed create form open for correction", async () => {
		mutateAsync.mockRejectedValueOnce(new Error("Unavailable"));
		await showLibraries();
		await screen.press("Create New Library");
		await screen.enter("My Photos", "Travel");
		await screen.press("Create");
		expect(alert).toHaveBeenLastCalledWith("Error", "Failed to create library");
		expect(document.querySelector<HTMLInputElement>('input[placeholder="My Photos"]')?.value).toBe("Travel");
		expect(close).not.toHaveBeenCalled();
	});
});
