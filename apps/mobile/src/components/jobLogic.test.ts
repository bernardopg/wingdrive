import { describe, expect, test } from "bun:test";
import type { ExtendedJobListItem, GenericProgress, JobStatus } from "@wingdrive/ts-client";
import { createInstance } from "i18next";
import { filterJobs, formatTimeAgo, getJobDisplayName, getJobSubtext } from "./jobLogic";

const progress: GenericProgress = {
	percentage: 0.5,
	phase: "Copying",
	current_path: null,
	message: "",
	completion: { completed: 3, total: 6, bytes_completed: null, total_bytes: null },
	performance: { rate: null, elapsed: null, estimated_remaining: null, error_count: 0, warning_count: 0 },
};

describe("job labels", () => {
	test("gives index and thumbnail jobs specific names and humanizes unknown job names", () => {
		expect(getJobDisplayName({ name: "indexer", action_context: null })).toBe("Indexing");
		expect(getJobDisplayName({ name: "thumbnail_generation", action_context: null })).toBe("Generating Thumbnails");
		expect(getJobDisplayName({ name: "volume_speed_test", action_context: null })).toBe("Volume Speed Test");
	});

	test("uses the origin action to identify copy, move, and delete jobs", () => {
		const actionContext = {
			initiated_at: "2026-12-01T12:00:00Z",
			initiated_by: null,
			action_input: null,
			context: null,
		} satisfies Omit<NonNullable<ExtendedJobListItem["action_context"]>, "action_type">;
		for (const [action_type, label] of [
			["files.copy", "Copying Files"],
			["files.move", "Moving Files"],
			["files.delete", "Deleting Files"],
			["locations.add", "Process Files"],
		]) {
			expect(getJobDisplayName({
				name: "process_files",
				action_context: { ...actionContext, action_type },
			})).toBe(label);
		}
	});

	test("prefers a status message or current phase over numeric progress", () => {
		const job = { status: "running", generic_progress: progress } as const;
		expect(getJobSubtext({ ...job, status_message: "Scanning photos", current_phase: "Discovery" }, "items"))
			.toBe("Scanning photos");
		expect(getJobSubtext({ ...job, current_phase: "Discovery" }, "items")).toBe("Discovery");
	});

	test("reports transfer bytes ahead of item counts and falls back to the status", () => {
		const transfer = {
			...progress,
			completion: { ...progress.completion, bytes_completed: 1536, total_bytes: 4096 },
		};
		expect(getJobSubtext({ status: "running", generic_progress: transfer }, "itens")).toBe("1.5 KB / 4.0 KB");
		expect(getJobSubtext({ status: "running", generic_progress: progress }, "itens")).toBe("3 / 6 itens");
		expect(getJobSubtext({
			status: "queued",
			generic_progress: { ...progress, completion: { ...progress.completion, completed: 0, total: 0 } },
		}, "items")).toBe("queued");
		expect(getJobSubtext({ status: "paused" }, "items")).toBe("paused");
	});

	test("formats elapsed time across minute, hour, and day boundaries", async () => {
		const t = await createInstance().init({
			lng: "pt",
			defaultNS: "common",
			resources: { pt: { common: {
				"Just now": "Agora mesmo",
				"{{count}}m ago": "Há {{count}}min",
				"{{count}}h ago": "Há {{count}}h",
				"{{count}}d ago": "Há {{count}}d",
			} } },
		});
		const now = new Date("2026-12-01T12:00:00Z");
		const ago = (minutes: number) => new Date(now.getTime() - minutes * 60_000);
		expect(formatTimeAgo(ago(0), t, now)).toBe("Agora mesmo");
		expect(formatTimeAgo(ago(59), t, now)).toBe("Há 59min");
		expect(formatTimeAgo(ago(60), t, now)).toBe("Há 1h");
		expect(formatTimeAgo(ago(1440), t, now)).toBe("Há 1d");
	});
});

test("active and completed tabs keep jobs in their original order", () => {
	const statuses: JobStatus[] = ["running", "queued", "completed", "cancelled", "paused", "failed"];
	const jobs = statuses.map((status, id) => ({ status, id }));

	expect(filterJobs(jobs, "active").map(({ id }) => id)).toEqual([0, 4]);
	expect(filterJobs(jobs, "completed").map(({ id }) => id)).toEqual([2, 5]);
	expect(filterJobs(jobs, "all")).toEqual(jobs);
});
