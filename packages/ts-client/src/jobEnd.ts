import type { WingDriveClient } from "./client";
import { WIRE_METHODS, type JobInfoOutput, type JobInfoQueryInput } from "./generated/types";

/**
 * How a job ended. The core keeps no output of a job, so that is gone with its event.
 *
 * `gone`: the core does not know the job. It stores no job that is missing in the job list, such as
 * the index of a volume, and forgets it at its end. How it ended is not known then.
 */
export type JobEnd =
	| { status: "completed" }
	| { status: "failed"; error: string }
	| { status: "cancelled" }
	| { status: "gone" };

/**
 * Asks the core whether a job ended, for `"Refresh"`: the event about its end can be among the
 * lost ones. Null while it still runs, and when the core gave no answer.
 */
export async function readJobEnd(client: Pick<WingDriveClient, "execute">, jobId: string): Promise<JobEnd | null> {
	const job = await client
		.execute<JobInfoQueryInput, JobInfoOutput | null>(WIRE_METHODS.libraryQueries["jobs.info"], { job_id: jobId })
		.catch(() => undefined);
	if (job === null) return { status: "gone" };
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
