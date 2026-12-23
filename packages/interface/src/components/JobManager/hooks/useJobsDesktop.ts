import {sounds} from '@wingdrive/assets/sounds';
import {jobAlert, useJobs as useJobsCore, type UseJobsReturn} from '@wingdrive/ts-client';
import {useVolumeIndexingStore} from '../../../stores/volumeIndexingStore';
import {useContext, useEffect, useRef} from 'react';
import {PlatformContext} from '../../../contexts/PlatformContext';
import {i18n} from '../../../i18n';
import {useNotificationSettings} from '../../../hooks/useNotificationSettings';
import {
	alertOnce,
	buildJobNotification,
	completionSound,
	isWindowFocused,
	type JobOutcome
} from '../jobNotification';
import {getJobDisplayName, type JobListItem} from '../types';

// Global throttle to prevent multiple sounds within 5 seconds
let lastSoundPlayedAt = 0;
const SOUND_THROTTLE_MS = 5000;

// Every useJobs instance sees the same event; announce it once per job.
const announcedJobs = new Set<string>();

/**
 * Desktop-specific wrapper around useJobs that adds:
 * - Notifications and sounds for ended jobs, as Settings > Notifications says
 * - Volume indexing tracking integration
 */
export function useJobs(): UseJobsReturn {
	const {setVolumeJob, clearVolumeJob} = useVolumeIndexingStore();
	const platform = useContext(PlatformContext);
	const jobsRef = useRef<JobListItem[]>([]);

	const settings = useNotificationSettings();

	const announceJobEnd = (jobId: string, outcome: JobOutcome, endedType?: string) => {
		if (announcedJobs.has(jobId)) return;
		const job = jobsRef.current.find((item) => item.id === jobId);
		const jobType = endedType ?? job?.name;
		if (!jobType) return;
		announcedJobs.add(jobId);
		setTimeout(() => announcedJobs.delete(jobId), 60_000);

		const focused = isWindowFocused();
		const actionType = job?.action_context?.action_type;
		const alert = jobAlert(settings, {jobType, actionType}, focused);
		alertOnce(jobId, focused, () => {
			if (alert.notify && job && platform?.showDesktopNotification) {
				// WingDrive has no sound for a failure, so the system may add its own.
				const silent = outcome === 'completed' || !alert.sound;
				const request = buildJobNotification(
					outcome,
					getJobDisplayName(job),
					(key) => i18n.t(key),
					silent
				);
				platform.showDesktopNotification(request).catch(() => {});
			}
			if (alert.sound && outcome === 'completed') {
				// Throttle: a batch of jobs that end together plays once
				const now = Date.now();
				if (now - lastSoundPlayedAt < SOUND_THROTTLE_MS) return;
				lastSoundPlayedAt = now;
				sounds[completionSound(jobType)]();
			}
		});
	};

	const jobs = useJobsCore({
		onJobFailed: (jobId) => announceJobEnd(jobId, 'failed'),
		onJobCompleted: (jobId, jobType) => announceJobEnd(jobId, 'completed', jobType)
	});

	// Ref for stable jobs access
	useEffect(() => {
		jobsRef.current = jobs.jobs;
	}, [jobs.jobs]);

	// Track volume indexing jobs
	useEffect(() => {
		jobs.jobs.forEach((job) => {
			if (job.name === 'indexer' && job.status === 'running') {
				const context = job.action_context?.context as any;
				const volumeFingerprint = context?.volume_fingerprint;
				if (volumeFingerprint && typeof volumeFingerprint === 'string') {
					setVolumeJob(volumeFingerprint, job.id);
				}
			}
		});
	}, [jobs.jobs, setVolumeJob]);

	// Clear volume jobs on completion/failure/cancellation
	useEffect(() => {
		// This effect watches for jobs that are no longer in the list or are no longer running
		const runningIndexerJobs = jobs.jobs.filter(
			(j) => j.name === 'indexer' && j.status === 'running'
		);

		// Find any volume jobs that need to be cleared
		jobsRef.current.forEach((prevJob) => {
			if (
				prevJob.name === 'indexer' &&
				!runningIndexerJobs.find((j) => j.id === prevJob.id)
			) {
				const context = prevJob.action_context?.context as any;
				const volumeFingerprint = context?.volume_fingerprint;
				if (volumeFingerprint && typeof volumeFingerprint === 'string') {
					clearVolumeJob(volumeFingerprint);
				}
			}
		});
	}, [jobs.jobs, clearVolumeJob]);

	return jobs;
}
