import { useLibraryQuery } from "../../../contexts/WingDriveContext";
import { useEvent } from "../../../hooks/useEvent";

/**
 * Lightweight hook for job count indicator.
 * Uses jobs.active query which only returns in-memory active jobs (not thousands from DB).
 * Events trigger a refetch rather than incrementing/decrementing counts manually.
 */
export function useJobCount() {
	const { data, refetch } = useLibraryQuery({
		type: "jobs.list",
		input: { status: null },
	});

	useEvent(
		["JobQueued", "JobStarted", "JobCompleted", "JobFailed", "JobCancelled", "JobPaused", "JobResumed"],
		() => void refetch(),
	);

	const jobs = data?.jobs ?? [];
	const runningCount = jobs.filter((j) => j.status === "running").length;
	const pausedCount = jobs.filter((j) => j.status === "paused").length;

	return {
		activeJobCount: runningCount + pausedCount,
		hasRunningJobs: runningCount > 0,
	};
}