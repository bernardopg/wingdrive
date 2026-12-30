import { useCallback } from "react";
import { readJobEnd, type EventOf, type GenericProgress, type JobOutput } from "@wingdrive/ts-client";
import { useWingDriveClient } from "../contexts/WingDriveContext";

/**
 * # Waiting on a dispatched job
 *
 * File actions return a `JobReceipt` as soon as the job is queued, so awaiting
 * the mutation only tells you the daemon accepted the request. Anything that
 * has to react to the result (refreshing a listing, reporting a failure) needs
 * the terminal job event instead.
 *
 * The wait is bounded: a job that never reports back resolves as `timeout` so
 * callers degrade to "assume it worked" instead of hanging forever. If the
 * dispatch itself throws, the error propagates to the caller.
 */

export type JobResult =
	/** The output is null when the event with it was lost: the core does not keep it. */
	| { status: "completed"; output: JobOutput }
	/** The job completed, but its output was lost with the event. Some of its items can have failed. */
	| { status: "resultLost" }
	| { status: "failed"; error: string }
	| { status: "cancelled" }
	| { status: "timeout" };

const DEFAULT_TIMEOUT_MS = 30_000;

/** Where the job is before it ends. */
export interface JobUpdate {
	jobId: string;
	/** Absent until the job reports progress for the first time. */
	progress?: number | null;
	generic?: GenericProgress | null;
}

type TerminalEvent = { jobId: string; result: JobResult };

const JOB_ENDS = ["JobCompleted", "JobFailed", "JobCancelled"] as const;

function terminalEvent(event: EventOf<(typeof JOB_ENDS)[number]>): TerminalEvent {
	if ("JobCompleted" in event) {
		const data = event.JobCompleted;
		return {
			jobId: data.job_id,
			result: { status: "completed", output: data.output },
		};
	}
	if ("JobFailed" in event) {
		const data = event.JobFailed;
		return { jobId: data.job_id, result: { status: "failed", error: data.error } };
	}
	return {
		jobId: event.JobCancelled.job_id,
		result: { status: "cancelled" },
	};
}

/**
 * Dispatches a job and waits for its terminal event.
 *
 * The subscription opens before `dispatch` runs: fast jobs (a single rename
 * or trash) finish within milliseconds, and subscribing after the receipt
 * arrived missed their event, so callers sat on the timeout. Events that
 * arrive before the receipt are buffered and matched once the id is known.
 *
 * The daemon sends `"Refresh"` when it lost events, and the end of this job can
 * be one of them. Then the wait asks the core for the job itself. Without that,
 * a dialog stayed busy until its timeout, which is an hour for a Wingdrop.
 *
 * `onUpdate` receives the job id once the daemon accepts the job, then each
 * progress report.
 */
export function useWaitForJob() {
	const client = useWingDriveClient();

	return useCallback(
		async <R extends { id: string }>(
			dispatch: () => Promise<R>,
			timeoutMs = DEFAULT_TIMEOUT_MS,
			onUpdate?: (update: JobUpdate) => void,
		): Promise<{ receipt: R; result: JobResult }> => {
			const seen = new Map<string, JobResult>();
			let jobId: string | null = null;
			const early = new Map<string, JobUpdate>();
			let settle: ((result: JobResult) => void) | null = null;
			let hasLostEvents = false;
			const readEnd = async (id: string): Promise<JobResult | null> => {
				const end = await readJobEnd(client, id);
				// The core stores every job that this waits for, so a missing one says nothing about its end.
				if (!end || end.status === "gone") return null;
				return end.status === "completed" ? { status: "resultLost" } : end;
			};

			const unsubscribe = await client
				.subscribeFiltered(
					{ event_types: [...JOB_ENDS, "Refresh", ...(onUpdate ? (["JobProgress"] as const) : [])] },
					(event) => {
						if (event === "Refresh") {
							if (jobId === null) hasLostEvents = true;
							else void readEnd(jobId).then((result) => result && settle?.(result));
							return;
						}
						if ("JobProgress" in event) {
							const { job_id, progress, generic_progress } = event.JobProgress;
							const update = { jobId: job_id, progress, generic: generic_progress };
							if (jobId === null) early.set(job_id, update);
							else if (job_id === jobId) onUpdate?.(update);
							return;
						}
						const terminal = terminalEvent(event);
						if (jobId === null) {
							seen.set(terminal.jobId, terminal.result);
						} else if (terminal.jobId === jobId) {
							settle?.(terminal.result);
						}
					},
				)
				.catch(() => null);

			try {
				const receipt = await dispatch();
				// Events keep going to the buffers until the id is set, so none falls in between.
				while (hasLostEvents) {
					hasLostEvents = false;
					const end = await readEnd(receipt.id);
					if (end && !seen.has(receipt.id)) seen.set(receipt.id, end);
				}
				jobId = receipt.id;
				const ended = seen.get(receipt.id);
				if (ended) return { receipt, result: ended };
				onUpdate?.(early.get(receipt.id) ?? { jobId: receipt.id });
				if (!unsubscribe) return { receipt, result: { status: "timeout" } };

				const result = await new Promise<JobResult>((resolve) => {
					const timer = setTimeout(
						() => resolve({ status: "timeout" }),
						timeoutMs,
					);
					settle = (r) => {
						clearTimeout(timer);
						resolve(r);
					};
				});
				return { receipt, result };
			} finally {
				unsubscribe?.();
			}
		},
		[client],
	);
}
