import { describe, expect, test } from "bun:test";
import type { Event, GenericProgress, WingPath } from "@wingdrive/ts-client/generated/types";
import { groupDeviceStorage, volumeIndexingUpdate, volumeUsage } from "./deviceStorage";

describe("overview storage", () => {
	test("groups visible volumes and jobs by device ID and physical locations by slug", () => {
		const phone = { id: "phone-id", slug: "moto-g7" };
		const card = { device_id: phone.id, name: "SD card", is_user_visible: true };
		const internal = { device_id: phone.id, name: "Internal", is_user_visible: true };
		const system = { device_id: phone.id, name: "System", is_user_visible: false };
		const remote = { device_id: "desktop-id", name: "Desktop disk", is_user_visible: true };
		const camera = {
			name: "Camera",
			wing_path: { Physical: { device_slug: phone.slug, path: "/DCIM" } } satisfies WingPath,
		};
		const cloud = { name: "Cloud archive", wing_path: { Content: { content_id: "archive" } } satisfies WingPath };
		const desktop = {
			name: "Pictures",
			wing_path: { Physical: { device_slug: "desktop", path: "/pictures" } } satisfies WingPath,
		};
		const job = { id: "scan", device_id: phone.id };
		const result = groupDeviceStorage([internal, system, remote, card], [camera, cloud, desktop], [job]);

		expect(result.volumesByDevice).toEqual(new Map([[phone.id, [internal, card]], ["desktop-id", [remote]]]));
		expect(result.locationsByDeviceSlug).toEqual(new Map([[phone.slug, [camera]], ["desktop", [desktop]]]));
		expect(result.jobsByDevice).toEqual(new Map([[phone.id, [job]]]));
	});

	test("handles missing capacity, empty volumes, and partially used volumes", () => {
		expect(volumeUsage({ total_capacity: 0, available_space: 0 })).toBeNull();
		expect(volumeUsage({ total_capacity: 100, available_space: 100 })).toEqual({
			totalCapacity: 100,
			availableBytes: 100,
			uniquePercent: 0,
			duplicatePercent: 0,
		});
		const usage = volumeUsage({ total_capacity: 200, available_space: 119 });
		expect(usage?.availableBytes).toBe(119);
		expect(usage?.uniquePercent).toBeCloseTo(28);
		expect(usage?.duplicatePercent).toBeCloseTo(12.5);
	});
});

describe("volume job events", () => {
	const job = { job_id: "scan", job_type: "indexer", device_id: "phone" };
	const task: GenericProgress = {
		percentage: 0.4,
		phase: "Indexing",
		current_path: null,
		message: "",
		completion: { completed: 8, total: 20, bytes_completed: 4096, total_bytes: 8192 },
		performance: { rate: 2, estimated_remaining: null, elapsed: null, error_count: 0, warning_count: 0 },
	};

	function progress(generic_progress: GenericProgress | null): Event {
		return { JobProgress: { ...job, progress: 40, message: null, generic_progress } };
	}

	test("updates only the volume's active job and fills missing metrics with zero", () => {
		expect(volumeIndexingUpdate(progress(task), "other-job")).toBeUndefined();
		expect(volumeIndexingUpdate(progress(task), undefined)).toBeUndefined();
		expect(volumeIndexingUpdate(progress(null), job.job_id)).toBeUndefined();
		expect(volumeIndexingUpdate(progress(task), job.job_id)).toEqual({
			filesIndexed: 8,
			bytesIndexed: 4096,
			percentage: 0.4,
			rate: 2,
		});

		expect(volumeIndexingUpdate(progress({
			...task,
			percentage: null,
			completion: { ...task.completion, completed: 0, bytes_completed: null },
			performance: { ...task.performance, rate: null },
		}), job.job_id)).toEqual({ filesIndexed: 0, bytesIndexed: 0, percentage: 0, rate: 0 });
	});

	test("clears the current job for completion, failure, or cancellation", () => {
		const terminalEvents: Event[] = [
			{ JobCompleted: { ...job, output: { type: "Success" } } },
			{ JobFailed: { ...job, error: "volume removed" } },
			{ JobCancelled: job },
		];
		for (const event of terminalEvents) {
			expect(volumeIndexingUpdate(event, "other-job")).toBeUndefined();
			expect(volumeIndexingUpdate(event, job.job_id)).toBeNull();
		}
		expect(volumeIndexingUpdate({ JobPaused: job }, job.job_id)).toBeUndefined();
		expect(volumeIndexingUpdate("CoreStarted", job.job_id)).toBeUndefined();
	});
});
