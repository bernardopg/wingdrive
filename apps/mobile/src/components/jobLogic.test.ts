import { describe, expect, test } from "bun:test";
import type { ExtendedJobListItem, GenericProgress, JobStatus } from "@wingdrive/ts-client";
import { createInstance } from "i18next";
import { filterJobs, formatTimeAgo, getJobDisplayName, getJobSubtext, getJobTarget, sortJobs } from "./jobLogic";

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
		expect(getJobDisplayName({ name: "wingdrop_send", action_context: null })).toBe("Sending with Wingdrop");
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
		expect(getJobSubtext({ status: "failed", error_message: "The disk is full" }, "items")).toBe("The disk is full");
		expect(getJobSubtext({ status: "failed" }, "items")).toBe("failed");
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

describe("job target and order", () => {
	const context = { initiated_at: "2026-12-01T12:00:00Z", initiated_by: null, context: null };

	test("names the folder, file or volume a job works on", () => {
		const target = (action_type: string, action_input: unknown, extra: unknown = null) => getJobTarget({
			action_context: { ...context, action_type, action_input, context: extra } as ExtendedJobListItem["action_context"],
		});
		expect(target("locations.add", { path: { Physical: { device_slug: "phone", path: "/storage/emulated/0/Photos/" } } }))
			.toBe("Photos");
		expect(target("locations.add", { path: { Local: { path: "C:\\Users\\me\\Docs" } } })).toBe("Docs");
		expect(target("files.copy", { source: "/home/me/report.pdf" })).toBe("report.pdf");
		expect(target("volumes.index", null, { volume_name: "Backup" })).toBe("Backup");
		expect(target("locations.add", null)).toBeNull();
		expect(getJobTarget({ action_context: null })).toBeNull();
	});

	test("lists active jobs first and then the most recent", () => {
		const job = (id: string, status: string, completed_at: string | null, started_at = "2026-12-01T10:00:00Z") =>
			({ id, status, created_at: "2026-12-01T09:00:00Z", started_at, completed_at }) as
				Pick<ExtendedJobListItem, "id" | "status" | "created_at" | "started_at" | "completed_at">;
		const sorted = sortJobs([
			job("old", "completed", "2026-12-01T10:05:00Z"),
			job("new", "completed", "2026-12-01T11:00:00Z"),
			job("running", "running", null, "2026-12-01T09:30:00Z"),
		]);
		expect(sorted.map((item) => item.id)).toEqual(["running", "new", "old"]);
	});
});
