import type { ExtendedJobListItem } from "@wingdrive/ts-client";
import type { TFunction } from "i18next";
import { formatBytes } from "../utils/formatBytes";

/** Names of job types whose action, if any, says nothing more useful. */
const JOB_NAMES: Record<string, string> = {
	file_undo: "Undoing changes",
	archive_compress: "Compressing files",
	archive_extract: "Extracting files",
	cloud_sync: "Cloud sync",
	source_sync: "Updating an adapter",
	delete_files: "Deleting Files",
	duplicate_detection: "Finding duplicates",
	redundancy_protect: "Copying to another disk",
	ocr: "Recognizing text",
	speech_to_text: "Transcribing audio",
};

export function getJobDisplayName(job: Pick<ExtendedJobListItem, "name" | "action_context">): string {
	if (job.name === "indexer") return "Indexing";
	if (job.name === "thumbnail_generation") return "Generating Thumbnails";
	if (job.name === "wingdrop_send") return "Sending with Wingdrop";

	if (job.action_context?.action_type) {
		const actionType = job.action_context.action_type;
		if (actionType === "files.copy") return "Copying Files";
		if (actionType === "files.move") return "Moving Files";
		if (actionType === "files.delete") return "Deleting Files";
	}

	const known = JOB_NAMES[job.name];
	if (known) return known;

	return job.name
		.split("_")
		.map((word) => word.charAt(0).toUpperCase() + word.slice(1))
		.join(" ");
}

/** Last segment of a path, without trailing separators. */
function lastSegment(path: string): string | null {
	const parts = path.split(/[\\/]/).filter(Boolean);
	return parts.length > 0 ? parts[parts.length - 1] : null;
}

/**
 * What a job works on, when its origin action says: the folder of a location, the file of a
 * copy, or the volume of a scan. Two indexing jobs are otherwise the same card.
 */
export function getJobTarget(job: Pick<ExtendedJobListItem, "action_context">): string | null {
	const context = job.action_context;
	if (!context) return null;

	const extra = context.context;
	if (extra && typeof extra === "object" && !Array.isArray(extra)) {
		for (const key of ["volume_name", "location_name", "pair_name"]) {
			const name = (extra as Record<string, unknown>)[key];
			if (typeof name === "string" && name) return name;
		}
	}

	const input = context.action_input;
	if (!input || typeof input !== "object" || Array.isArray(input)) return null;
	const fields = input as Record<string, unknown>;
	for (const key of ["path", "source", "target"]) {
		const value = fields[key];
		if (typeof value === "string" && value) return lastSegment(value);
		if (value && typeof value === "object" && !Array.isArray(value)) {
			for (const variant of Object.values(value as Record<string, unknown>)) {
				if (variant && typeof variant === "object" && !Array.isArray(variant)) {
					const path = (variant as Record<string, unknown>).path;
					if (typeof path === "string" && path) return lastSegment(path);
				}
			}
		}
	}
	return null;
}

/** Running and paused jobs first, then the most recent. The core lists the oldest first. */
export function sortJobs<T extends Pick<ExtendedJobListItem, "status" | "created_at" | "started_at" | "completed_at">>(
	jobs: readonly T[],
): T[] {
	const active = (job: T) => (job.status === "running" || job.status === "paused" ? 1 : 0);
	const time = (job: T) => Date.parse(job.completed_at ?? job.started_at ?? job.created_at) || 0;
	return [...jobs].sort((a, b) => active(b) - active(a) || time(b) - time(a));
}

export function getJobSubtext(
	job: Pick<ExtendedJobListItem, "status" | "status_message" | "current_phase" | "generic_progress" | "error_message">,
	itemsLabel: string,
): string {
	if (job.status === "failed" && job.error_message) return job.error_message;
	if (job.status_message) return job.status_message;
	if (job.current_phase) return job.current_phase;

	if (job.generic_progress?.completion) {
		const { completed, total, bytes_completed, total_bytes } =
			job.generic_progress.completion;
		if (bytes_completed && total_bytes) {
			return `${formatBytes(bytes_completed)} / ${formatBytes(total_bytes)}`;
		}
		if (completed && total) {
			return `${completed} / ${total} ${itemsLabel}`;
		}
	}

	return job.status;
}

export function formatTimeAgo(date: Date, t: TFunction<"common">, now = new Date()): string {
	const diffMs = now.getTime() - date.getTime();
	const diffMins = Math.floor(diffMs / 60000);

	if (diffMins < 1) return t("Just now");
	if (diffMins < 60) return t("{{count}}m ago", { count: diffMins });

	const diffHours = Math.floor(diffMins / 60);
	if (diffHours < 24) return t("{{count}}h ago", { count: diffHours });

	const diffDays = Math.floor(diffHours / 24);
	return t("{{count}}d ago", { count: diffDays });
}
export type JobFilter = "all" | "active" | "completed";

export function filterJobs<T extends Pick<ExtendedJobListItem, "status">>(jobs: readonly T[], filter: JobFilter): T[] {
	return jobs.filter((job) => {
		if (filter === "active") return job.status === "running" || job.status === "paused";
		if (filter === "completed") return job.status === "completed" || job.status === "failed";
		return true;
	});
}
