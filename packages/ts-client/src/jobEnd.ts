import type { WingDriveClient } from "./client";
import { WIRE_METHODS, type JobInfoOutput, type JobInfoQueryInput } from "./generated/types";

/** How a job ended. The core keeps no output of a job, so that is gone with its event. */
export type JobEnd = { status: "completed" } | { status: "failed"; error: string } | { status: "cancelled" };

/**
 * Asks the core whether a job ended, for `"Refresh"`: the event about its end can be among the
 * lost ones. Null while it still runs, and when the core cannot say.
 */
export async function readJobEnd(client: Pick<WingDriveClient, "execute">, jobId: string): Promise<JobEnd | null> {
	const job = await client
		.execute<JobInfoQueryInput, JobInfoOutput | null>(WIRE_METHODS.libraryQueries["jobs.info"], { job_id: jobId })
		.catch(() => null);
	switch (job?.status) {
		case "completed":
		case "cancelled":
			return { status: job.status };
		case "failed":
			return { status: "failed", error: job.error_message ?? "" };
		default:
			return null;
	}
}
