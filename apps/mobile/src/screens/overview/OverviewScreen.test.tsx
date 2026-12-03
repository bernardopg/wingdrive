import { describe, expect, test } from "bun:test";
import type { ExtendedJobListItem, LibraryStatistics, Volume } from "@wingdrive/ts-client";
import { router, screen } from "../../__fixtures__/screenTest";
import { jobControls, jobsData, registerScreenTest, queries, queryNormalized } from "../../__fixtures__/screenClient";

registerScreenTest();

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
