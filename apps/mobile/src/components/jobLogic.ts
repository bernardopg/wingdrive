import type { ExtendedJobListItem } from "@wingdrive/ts-client";
import type { TFunction } from "i18next";
import { formatBytes } from "../utils/formatBytes";

export function getJobDisplayName(job: Pick<ExtendedJobListItem, "name" | "action_context">): string {
	if (job.name === "indexer") return "Indexing";
	if (job.name === "thumbnail_generation") return "Generating Thumbnails";

	if (job.action_context?.action_type) {
		const actionType = job.action_context.action_type;
		if (actionType === "files.copy") return "Copying Files";
		if (actionType === "files.move") return "Moving Files";
		if (actionType === "files.delete") return "Deleting Files";
	}

	return job.name
		.split("_")
		.map((word) => word.charAt(0).toUpperCase() + word.slice(1))
		.join(" ");
}

export function getJobSubtext(
	job: Pick<ExtendedJobListItem, "status" | "status_message" | "current_phase" | "generic_progress">,
	itemsLabel: string,
): string {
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
