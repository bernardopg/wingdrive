import { act } from "react";
import { afterEach, describe, expect, test } from "bun:test";
import type { ExtendedJobListItem, LibraryStatistics, Volume } from "@wingdrive/ts-client";
import type { LibraryAccess } from "@wingdrive/ts-client/generated/types";
import { libraryAccess, request, wantsToManage } from "../../__fixtures__/access";
import { router, screen } from "../../__fixtures__/screenTest";
import { coreQuery, jobControls, jobsData, registerScreenTest, queries, queryNormalized } from "../../__fixtures__/screenClient";
import { useAccessStore } from "../../stores/access";

registerScreenTest();
afterEach(() => useAccessStore.setState({ quiet: [], asked: [], later: [] }));

const { default: OverviewRoute } = await import("../../app/(drawer)/(tabs)/overview");

const statistics = {
	total_files: 15,
	total_size: 64,
	location_count: 3,
	tag_count: 2,
	device_count: 1,
	unique_content_count: 4,
	total_capacity: 0,
	available_capacity: 0,
	thumbnail_count: 0,
	database_size: 2 ** 20,
	last_indexed: null,
	updated_at: "2026-12-01T00:00:00Z",
} satisfies LibraryStatistics;

const detected = {
	id: "media",
	fingerprint: "media-fingerprint",
	volume_type: "Primary",
	is_user_visible: true,
	total_capacity: 2 ** 31,
	available_space: 2 ** 30,
} satisfies Partial<Volume>;

const runningJob: ExtendedJobListItem = {
	id: "scan", name: "indexer", status: "running", progress: 35, device_id: "phone",
	action_type: "locations.add",
	action_context: {
		action_type: "locations.add", action_input: { path: "/Documents/Invoices" },
		initiated_at: statistics.updated_at, initiated_by: null, context: null,
	},
	created_at: statistics.updated_at, started_at: statistics.updated_at, completed_at: null,
};

describe("Overview screen", () => {
	test("distinguishes a loading query from a failed query with no cached library", async () => {
		queries.set("libraries.info", { isLoading: true });
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("Loading library statistics...");

		queries.set("libraries.info", { error: new Error("Library unavailable") });
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("Library unavailable");
		expect(screen.text()).not.toContain("Loading library statistics...");
	});

	test("displays detected capacity and connects search, jobs and storage to their routes", async () => {
		queries.set("libraries.info", { data: { name: "Field notes", statistics } });
		queries.set("volumes.list", { data: { volumes: [detected] } });
		await screen.render(<OverviewRoute />);
		expect(queryNormalized).toHaveBeenCalledWith({
			query: "volumes.list", input: { filter: "All" }, resourceType: "volume",
		});
		expect(screen.text()).toContain("Field notes");
		expect(screen.text()).toContain("2.0 GB");
		expect(screen.text()).toContain("1.0 GB used");
		expect(screen.text()).toContain("4 unique files");

		await screen.press("Search library");
		expect(router.push).toHaveBeenLastCalledWith("/search");
		await screen.press("Jobs history");
		expect(router.push).toHaveBeenLastCalledWith("/jobs");
		await screen.press("Add Storage");
		expect(router.navigate).toHaveBeenLastCalledWith("/browse");
	});

	test("shows one entry for everything that waits, and none when nothing does", async () => {
		const show = async (...libraries: LibraryAccess[]) => {
			queries.set("libraries.info", { data: { name: "Field notes", statistics } });
			queries.set("libraries.list", { data: libraries.map(({ library_id, library_name }) => ({ id: library_id, name: library_name })) });
			coreQuery.mockImplementation(async (_method, input) =>
				libraries.find(({ library_id }) => library_id === (input as { library_id: string }).library_id));
			await screen.render(<OverviewRoute />);
		};
		const until = async (text: string) => {
			for (const deadline = Date.now() + 2000; !screen.text().includes(text); await act(async () => Bun.sleep(1))) {
				if (Date.now() > deadline) throw new Error(`Not shown: ${text}`);
			}
		};
		await show();
		expect(screen.text()).not.toContain("Waiting for");

		await show(libraryAccess("Work", { manager_name: "Desk" }));
		await until("Waiting for another deviceWork: Desk has to confirm this phone");
		await show(libraryAccess("Work", { manager_name: "Desk" }), libraryAccess("Photos"));
		await until("Waiting for your answerPhotos: who manages this library? and 1 more");
		await screen.press("Waiting for your answer");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/library-access", params: { id: "photos" } });

		// Questions that were put aside come back, the ones of other devices before the libraries.
		useAccessStore.setState({ quiet: ["server"], later: ["1"] });
		queries.set("access.requests", { data: [wantsToManage("1"), request("2", { type: "look" }, "Server")] });
		await show();
		await until("Waiting for your answerDesk wants to manage Photos and 1 more");
		await screen.press("Waiting for your answer");
		expect(useAccessStore.getState()).toMatchObject({ quiet: [], asked: ["server"], later: [] });
	});

	test("shows job targets and sends pause, resume and cancel to the correct jobs", async () => {
		queries.set("libraries.info", { data: { name: "Field notes", statistics } });
		jobsData.jobs = [
			{ ...runningJob, id: "archived", name: "finished_scan", status: "completed", action_context: null, progress: null },
			{ ...runningJob, id: "paused", name: "copy", status: "paused", action_context: null },
			runningJob,
		];
		jobsData.activeJobCount = 2;
		jobsData.hasRunningJobs = true;
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("Indexing");
		expect(screen.text()).toContain("Invoices");
		expect(screen.text()).not.toContain("Finished Scan");
		await screen.press("Pause");
		await screen.press("Resume");
		await screen.press("Cancel");
		expect(jobControls.pause).toHaveBeenCalledWith("scan");
		expect(jobControls.resume).toHaveBeenCalledWith("paused");
		expect(jobControls.cancel).toHaveBeenCalledWith("paused");
		await screen.press("Show All");
		expect(screen.text()).toContain("Finished Scan");
		await screen.press("Active Only");
		expect(screen.text()).not.toContain("Finished Scan");
	});

	test("distinguishes loading jobs and a history with no active jobs", async () => {
		queries.set("libraries.info", { data: { name: "Field notes", statistics } });
		jobsData.isLoading = true;
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("Loading jobs...");
		jobsData.isLoading = false;
		jobsData.jobs = [{ ...runningJob, name: "finished_scan", status: "completed" }];
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("No active jobs");
		await screen.press("Show All");
		expect(screen.text()).toContain("Finished Scan");
		expect(screen.text()).not.toContain("Pause");
	});

	test("reports a failed jobs query when Overview has no cached jobs", async () => {
		queries.set("libraries.info", { data: { name: "Field notes", statistics } });
		jobsData.error = new Error("Jobs service unavailable");
		await screen.render(<OverviewRoute />);
		expect(screen.text()).toContain("Jobs service unavailable");
	});
});
