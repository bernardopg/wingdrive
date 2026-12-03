import { describe, expect, test } from "bun:test";
import { act } from "react";
import { screen, screenQueryClient } from "../../__fixtures__/screenTest";
import {
	coreAction, coreQuery, libraryAction, libraryQuery, mobileQueryHooks, registerScreenTest, setCurrentLibrary,
} from "../../__fixtures__/screenClient";

registerScreenTest();

const { useCoreAction, useCoreQuery, useLibraryAction, useLibraryQuery } = mobileQueryHooks;

function LibrarySettings({ enabled }: { enabled: boolean }) {
	useLibraryQuery("config.library.get", null, { enabled, notifyOnChangeProps: [] });
	return null;
}

describe("mobile query hooks", () => {
	test("does not fetch an enabled library query before a library is selected", async () => {
		libraryQuery.mockResolvedValue({});
		await screen.render(<LibrarySettings enabled />);
		expect(libraryQuery).not.toHaveBeenCalled();
	});

	test("honors a disabled query and keys requests by the selected library", async () => {
		libraryQuery.mockResolvedValue({});
		setCurrentLibrary("photos");
		await screen.render(<LibrarySettings enabled={false} />);
		expect(libraryQuery).not.toHaveBeenCalled();

		await screen.render(<LibrarySettings enabled />);
		expect(libraryQuery).toHaveBeenCalledWith("config.library.get", null);
		expect(screenQueryClient.getQueryState(["library", "photos", "config.library.get", null])?.status).toBe("success");

		await act(async () => setCurrentLibrary("work"));
		expect(libraryQuery).toHaveBeenCalledTimes(2);
		expect(screenQueryClient.getQueryState(["library", "work", "config.library.get", null])?.status).toBe("success");
	});

	test("reads the core without a selected library and preserves the input in the cache key", async () => {
		const libraries = [{ id: "photos", name: "Photos" }];
		coreQuery.mockResolvedValue(libraries);
		function Libraries() {
			useCoreQuery("libraries.list", { include_stats: false }, { notifyOnChangeProps: [] });
			return null;
		}

		await screen.render(<Libraries />);
		expect(coreQuery).toHaveBeenCalledWith("libraries.list", { include_stats: false });
		expect(screenQueryClient.getQueryData(["core", "libraries.list", { include_stats: false }])).toEqual(libraries);
		expect(libraryQuery).not.toHaveBeenCalled();
	});

	test("sends each action to its client scope and reports the library error", async () => {
		const rejected = new Error("Location is busy");
		coreAction.mockResolvedValue({});
		libraryAction.mockRejectedValue(rejected);
		const error = Promise.withResolvers<Error>();
		function Controls() {
			const restore = useCoreAction("trash.restore");
			const remove = useLibraryAction("locations.remove", { onError: error.resolve });
			return <>
				<button onClick={() => restore.mutate({ ids: ["note"] })}>Restore</button>
				<button onClick={() => remove.mutate({ location_id: "photos" })}>Remove location</button>
			</>;
		}

		await screen.render(<Controls />);
		await screen.press("Restore");
		expect(coreAction).toHaveBeenCalledWith("trash.restore", { ids: ["note"] });
		await screen.press("Remove location");
		expect(libraryAction).toHaveBeenCalledWith("locations.remove", { location_id: "photos" });
		await expect(error.promise).resolves.toBe(rejected);
	});
});
