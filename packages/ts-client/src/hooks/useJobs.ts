import {useCallback, useEffect, useMemo, useRef, useState} from 'react';
import type {EventOf, EventVariant} from '../event-filter';
import type {JobListItem, GenericProgress, JobOutput} from '../generated/types';
import {useLibraryMutation} from './useMutation';
import {useLibraryQuery} from './useQuery';
import {useWingDriveClient} from './useClient';

// Speed sample for historical graph
export interface SpeedSample {
	timestamp: number; // Date.now()
	bytesPerSecond: number;
}

// Extended job with runtime progress fields from JobProgress events
export type ExtendedJobListItem = JobListItem & {
	current_phase?: string;
	current_path?: any;
	status_message?: string;
	generic_progress?: GenericProgress;
};

// Re-export GenericProgress for convenience
export type {GenericProgress};

// Downsample speed history to max 100 samples
function downsampleSpeedHistory(samples: SpeedSample[]): SpeedSample[] {
	if (samples.length <= 100) return samples;

	const step = Math.ceil(samples.length / 100);
	const downsampled: SpeedSample[] = [];

	for (let i = 0; i < samples.length; i += step) {
		// Average the samples in this bucket
		const bucket = samples.slice(i, i + step);
		const avgRate =
			bucket.reduce((sum, s) => sum + s.bytesPerSecond, 0) / bucket.length;
		downsampled.push({
			timestamp: bucket[0].timestamp,
			bytesPerSecond: avgRate
		});
	}

	return downsampled;
}

/** First wait before asking for the job events again after a refusal; doubles up to the maximum. */
export const JOB_RESUBSCRIBE_BASE_MS = 1000;
export const JOB_RESUBSCRIBE_MAX_MS = 30_000;
/** How often the job list is read while there is no event subscription. */
export const JOB_POLL_FALLBACK_MS = 2000;

/** Lost events need no handling here: the provider reads the list again. */
const JOB_EVENTS = [
	'JobQueued',
	'JobStarted',
	'JobProgress',
	'JobCompleted',
	'JobFailed',
	'JobPaused',
	'JobResumed',
	'JobCancelled'
] as const satisfies readonly EventVariant[];

type JobControl = "pause" | "resume" | "cancel";

export interface UseJobsOptions {
	/** Report rejected controls and operations the core declined. */
	onJobControlError?: (operation: JobControl, error?: unknown) => void;
	/**
	 * Callback when a job completes successfully
	 */
	onJobCompleted?: (jobId: string, jobType: string, output: JobOutput) => void;
	/**
	 * Callback when a job fails, with the reason of the core
	 */
	onJobFailed?: (jobId: string, jobType: string, error: string) => void;
	/**
	 * Callback when a job is cancelled
	 */
	onJobCancelled?: (jobId: string) => void;
}

export interface UseJobsReturn {
	jobs: ExtendedJobListItem[];
	activeJobCount: number;
	hasRunningJobs: boolean;
	pause: (jobId: string) => Promise<void>;
	resume: (jobId: string) => Promise<void>;
	cancel: (jobId: string) => Promise<void>;
	isLoading: boolean;
	error: any;
	getSpeedHistory: (jobId: string) => SpeedSample[];
}

/**
 * Core job management hook - shared between desktop and mobile.
 * Handles job list queries, event subscriptions, and speed history tracking.
 */
export function useJobs(options: UseJobsOptions = {}): UseJobsReturn {
	const {onJobCompleted, onJobFailed, onJobCancelled, onJobControlError} = options;
	const [jobs, setJobs] = useState<ExtendedJobListItem[]>([]);
	const client = useWingDriveClient();

	// Speed history for graphing (job_id -> samples)
	const speedHistoryRef = useRef<Map<string, SpeedSample[]>>(new Map());

	// Memoize input to prevent object recreation on every render
	const input = useMemo(() => ({status: null}), []);

	const {data, isLoading, error, refetch} = useLibraryQuery({
		type: 'jobs.list',
		input
	});

	const pauseMutation = useLibraryMutation('jobs.pause');
	const resumeMutation = useLibraryMutation('jobs.resume');
	const cancelMutation = useLibraryMutation('jobs.cancel');

	// Ref for stable refetch access
	const refetchRef = useRef(refetch);
	useEffect(() => {
		refetchRef.current = refetch;
	}, [refetch]);

	// Throttles refetches triggered by progress for jobs not yet listed
	const lastUnknownRefetchRef = useRef(0);

	// Ref for stable jobs access to avoid stale closures in event handlers
	const jobsRef = useRef<ExtendedJobListItem[]>([]);
	useEffect(() => {
		jobsRef.current = jobs;
	}, [jobs]);

	// Callbacks are held in a ref so the event subscription below does not
	// depend on them: inline arrow props from components otherwise recreated
	// the subscription (and its TCP connection) on every render.
	const callbacksRef = useRef({
		onJobCompleted,
		onJobFailed,
		onJobCancelled,
	});
	useEffect(() => {
		callbacksRef.current = { onJobCompleted, onJobFailed, onJobCancelled };
	});

	useEffect(() => {
		if (data?.jobs) {
			setJobs(data.jobs as ExtendedJobListItem[]);
		}
	}, [data]);

	// Single subscription for all job events
	useEffect(() => {
		if (!client) return;

		let unsubscribe: (() => void) | undefined;
		let isCancelled = false;

		const handleEvent = (event: EventOf<(typeof JOB_EVENTS)[number]>) => {
			if ('JobStarted' in event) {
				refetchRef.current();
			} else if (
				'JobQueued' in event ||
				'JobCompleted' in event ||
				'JobFailed' in event ||
				'JobPaused' in event ||
				'JobResumed' in event ||
				'JobCancelled' in event
			) {
				if (
					'JobCompleted' in event ||
					'JobFailed' in event ||
					'JobCancelled' in event
				) {
					const jobId =
						'JobCompleted' in event
							? event.JobCompleted.job_id
							: 'JobFailed' in event
								? event.JobFailed.job_id
								: event.JobCancelled.job_id;

					if (jobId) {
						// Set progress to 100% on completion so the UI
						// doesn't stay at 0% when a job finishes before
						// a throttled progress update is emitted.
						if ('JobCompleted' in event) {
							setJobs((prev) =>
								prev.map((job) =>
									job.id === jobId
										? { ...job, progress: 1.0 }
										: job
								)
							);
						}

						// Clean up speed history for completed/failed/cancelled jobs
						speedHistoryRef.current.delete(jobId);

						// Call callbacks
						if ('JobCompleted' in event) {
							const { job_type, output } = event.JobCompleted;
							callbacksRef.current.onJobCompleted?.(jobId, job_type, output);
						} else if ('JobFailed' in event) {
							const { job_type, error } = event.JobFailed;
							callbacksRef.current.onJobFailed?.(jobId, job_type, error);
						} else if ('JobCancelled' in event) {
							callbacksRef.current.onJobCancelled?.(jobId);
						}
					}
				}
				refetchRef.current();
			} else if ('JobProgress' in event) {
				const progressData = event.JobProgress;
				if (!progressData) return;

				// Collect speed history for graphing
				if (progressData.generic_progress?.performance?.rate) {
					const jobId = progressData.job_id;
					const rate = progressData.generic_progress.performance.rate;

					const samples = speedHistoryRef.current.get(jobId) || [];
					samples.push({
						timestamp: Date.now(),
						bytesPerSecond: rate
					});

					// Downsample if we have too many samples
					if (samples.length > 100) {
						speedHistoryRef.current.set(
							jobId,
							downsampleSpeedHistory(samples)
						);
					} else {
						speedHistoryRef.current.set(jobId, samples);
					}
				}

				// The list can be fetched before a new job's row says "running"
				// (or before the row exists), and no further lifecycle event
				// arrives until the job ends, so progress has to fix both.
				if (!jobsRef.current.some((job) => job.id === progressData.job_id)) {
					const now = Date.now();
					if (now - lastUnknownRefetchRef.current > 1000) {
						lastUnknownRefetchRef.current = now;
						refetchRef.current();
					}
				}

				setJobs((prev) =>
					prev.map((job) => {
						if (job.id !== progressData.job_id) return job;

						const generic = progressData.generic_progress;

						return {
							...job,
							// Only queued rows are promoted; a paused job can still
							// flush one last progress update.
							status: job.status === 'queued' ? 'running' : job.status,
							progress: progressData.progress,
							...(generic && {
								current_phase: generic.phase,
								current_path: generic.current_path,
								status_message: generic.message,
								generic_progress: generic
							})
						};
					})
				);
			}
		};

		const filter = {event_types: JOB_EVENTS};

		// A subscription that the daemon or the bridge refuses would leave the list
		// frozen at its first load. Until one is accepted the list is polled, and the
		// subscription is tried again with a growing delay.
		let attempt = 0;
		let retryTimer: ReturnType<typeof setTimeout> | undefined;
		let pollTimer: ReturnType<typeof setInterval> | undefined;

		const subscribe = () => {
			client
				.subscribeFiltered(filter, handleEvent)
				.then((unsub: () => void) => {
					if (isCancelled) {
						unsub();
						return;
					}
					unsubscribe = unsub;
					if (pollTimer !== undefined) {
						clearInterval(pollTimer);
						pollTimer = undefined;
						// Events sent while there was no subscription are gone; read the list once.
						refetchRef.current();
					}
					attempt = 0;
				})
				.catch((error: unknown) => {
					if (isCancelled) return;
					console.error('Failed to subscribe to job events; polling the job list instead:', error);
					pollTimer ??= setInterval(() => refetchRef.current(), JOB_POLL_FALLBACK_MS);
					const delay = Math.min(JOB_RESUBSCRIBE_MAX_MS, JOB_RESUBSCRIBE_BASE_MS * 2 ** attempt);
					attempt += 1;
					retryTimer = setTimeout(subscribe, delay);
				});
		};
		subscribe();

		return () => {
			isCancelled = true;
			clearTimeout(retryTimer);
			clearInterval(pollTimer);
			unsubscribe?.();
		};
	}, [client]);

	const controls = {
		pause: pauseMutation.mutateAsync,
		resume: resumeMutation.mutateAsync,
		cancel: cancelMutation.mutateAsync,
	};
	const controlJob = async (operation: JobControl, jobId: string) => {
		let result;
		try {
			result = await controls[operation]({ job_id: jobId });
		} catch (error) {
			console.error(`Failed to ${operation} job:`, error);
			onJobControlError?.(operation, error);
			return;
		}
		if (!result.success) {
			console.error(`Failed to ${operation} job:`, jobId);
			onJobControlError?.(operation);
		}
	};

	const runningCount = jobs.filter((j) => j.status === 'running').length;
	const pausedCount = jobs.filter((j) => j.status === 'paused').length;

	// Helper to get speed history for a job (memoized to prevent re-creation)
	const getSpeedHistory = useCallback((jobId: string): SpeedSample[] => {
		return speedHistoryRef.current.get(jobId) || [];
	}, []);

	return {
		jobs,
		activeJobCount: runningCount + pausedCount,
		hasRunningJobs: runningCount > 0,
		pause: (jobId) => controlJob("pause", jobId),
		resume: (jobId) => controlJob("resume", jobId),
		cancel: (jobId) => controlJob("cancel", jobId),
		isLoading,
		error,
		getSpeedHistory
	};
}
