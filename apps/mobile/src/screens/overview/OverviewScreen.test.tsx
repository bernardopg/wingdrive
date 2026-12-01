import { useRef } from "react";
import { beforeEach, describe, expect, mock, test } from "bun:test";
import type { LibraryStatistics, Volume } from "@wingdrive/ts-client";
import { screen, Text, View } from "../../__fixtures__/screenTest";
import { queries, queryNormalized } from "../../__fixtures__/screenClient";

const router = { push: mock(), navigate: mock() };
mock.module("expo-router", () => ({ useRouter: () => router }));
mock.module("expo-blur", () => ({ BlurView: View }));
mock.module("@callstack/liquid-glass", () => ({ isLiquidGlassSupported: false, LiquidGlassView: View }));
mock.module("@react-native-community/slider", () => ({ default: () => null }));
mock.module("phosphor-react-native", () => ({
	CircleNotch: () => <span>Running jobs</span>,
	ListBullets: () => <span>Jobs history</span>,
	MagnifyingGlass: () => null,
	X: () => null,
}));
mock.module("react-native-reanimated", () => ({
	default: { View, Text, ScrollView: View },
	useSharedValue: (value: number) => useRef({ value }).current,
	useAnimatedScrollHandler: () => undefined,
	useAnimatedStyle: () => undefined,
	withTiming: (value: number) => value,
	withRepeat: (value: number) => value,
	Easing: { out: () => undefined },
	interpolate: () => 0,
	Extrapolation: { CLAMP: "clamp" },
}));
mock.module("../../hooks/useJobs", () => ({
	useJobs: () => ({ jobs: [], activeJobCount: 0, hasRunningJobs: false }),
}));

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

beforeEach(() => {
	router.push.mockClear();
	router.navigate.mockClear();
});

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
