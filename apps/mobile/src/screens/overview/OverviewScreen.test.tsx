import { describe, expect, test } from "bun:test";
import type { LibraryStatistics, Volume } from "@wingdrive/ts-client";
import { router, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, queries, queryNormalized } from "../../__fixtures__/screenClient";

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
});
