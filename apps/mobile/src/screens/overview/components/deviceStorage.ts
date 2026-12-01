import type { Event, JobListItem, Location, Volume } from "@wingdrive/ts-client/generated/types";

function groupBy<T>(items: readonly T[], keyOf: (item: T) => string | undefined): Map<string, T[]> {
	const groups = new Map<string, T[]>();
	for (const item of items) {
		const key = keyOf(item);
		if (key === undefined) continue;
		const group = groups.get(key);
		if (group) group.push(item);
		else groups.set(key, [item]);
	}
	return groups;
}

export function groupDeviceStorage<
	V extends Pick<Volume, "device_id" | "is_user_visible">,
	L extends Pick<Location, "wing_path">,
	J extends Pick<JobListItem, "device_id">,
>(volumes: readonly V[], locations: readonly L[], jobs: readonly J[]) {
	return {
		volumesByDevice: groupBy(volumes, (volume) =>
			volume.is_user_visible !== false ? volume.device_id : undefined,
		),
		locationsByDeviceSlug: groupBy(locations, ({ wing_path }) =>
			"Physical" in wing_path ? wing_path.Physical.device_slug : undefined,
		),
		jobsByDevice: groupBy(jobs, (job) => job.device_id),
	};
}

export interface IndexingProgress {
	filesIndexed: number;
	bytesIndexed: number;
	percentage: number;
	rate: number;
}

/** A missing update leaves the current progress visible. A terminal event clears it. */
export function volumeIndexingUpdate(
	event: Event,
	jobId: string | undefined,
): IndexingProgress | null | undefined {
	if (!jobId || !event || typeof event !== "object") return undefined;
	if ("JobProgress" in event) {
		const { job_id, generic_progress: progress } = event.JobProgress;
		if (job_id !== jobId || !progress) return undefined;
		return {
			filesIndexed: progress.completion?.completed || 0,
			bytesIndexed: progress.completion?.bytes_completed || 0,
			percentage: progress.percentage || 0,
			rate: progress.performance?.rate || 0,
		};
	}

	if ("JobCompleted" in event && event.JobCompleted.job_id === jobId) return null;
	if ("JobFailed" in event && event.JobFailed.job_id === jobId) return null;
	if ("JobCancelled" in event && event.JobCancelled.job_id === jobId) return null;
	return undefined;
}

export function volumeUsage(
	volume: Pick<Volume, "total_capacity" | "available_space">,
) {
	const totalCapacity = volume.total_capacity;
	if (!totalCapacity) return null;
	const availableBytes = volume.available_space || 0;
	const usedBytes = totalCapacity - availableBytes;
	const uniqueBytes = Math.floor(usedBytes * 0.7);
	const duplicateBytes = usedBytes - uniqueBytes;
	return {
		totalCapacity,
		availableBytes,
		uniquePercent: (uniqueBytes / totalCapacity) * 100,
		duplicatePercent: (duplicateBytes / totalCapacity) * 100,
	};
}
