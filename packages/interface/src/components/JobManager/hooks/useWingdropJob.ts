import {useTranslation} from '../../../i18n';
import {useOutgoingDrops, useTimeLeft} from '../../Wingdrop/useDrops';
import {describeSentDrop, describeWingdropError} from '../../Wingdrop/wingdropErrors';
import {WINGDROP_SEND, type JobListItem} from '../types';

/** The file a job works on. */
function currentFile(job: JobListItem): string | undefined {
	const path = job.generic_progress?.current_path;
	if (!path || !('Physical' in path)) return undefined;
	return path.Physical.path.split(/[\\/]/).pop() || undefined;
}

/**
 * Where a Wingdrop this device sends stands, or why it failed: the same words as in the Wingdrop
 * window, from the same list. Null for other jobs, and for a drop there is nothing to say about.
 *
 * The core knows the drops since it started. A failed one from before that has the error of its job.
 */
export function useWingdropJob(job: JobListItem): string | null {
	const {t} = useTranslation('dialogs');
	const isDrop = job.name === WINGDROP_SEND;
	const failed = isDrop && job.status === 'failed';
	const running = isDrop && job.status === 'running';
	const {data: sent} = useOutgoingDrops({enabled: failed || running});
	const drop = sent?.find((drop) => drop.job_id === job.id);
	const time = useTimeLeft(running && drop?.state === 'waiting' ? drop.expires_at : null);
	if (failed) {
		if (drop) return describeSentDrop(drop);
		return job.error_message ? describeWingdropError(job.error_message) : null;
	}
	if (!running || !drop) return null;
	const name = drop.device_name;
	switch (drop.state) {
		case 'offering':
			return t('wingdrop.offering');
		case 'waiting':
			return time ? t('wingdrop.waitingForTime', {name, time}) : t('wingdrop.waitingFor', {name});
		case 'sending': {
			const file = currentFile(job);
			return file ? t('jobs.wingdropSending', {file, name}) : t('wingdrop.sendingTo', {name});
		}
		case 'paused':
			return t('wingdrop.waitingForReturn', {name});
		default:
			return null;
	}
}
