import {useLibraryQuery} from '../../../contexts/WingDriveContext';
import {i18n} from '../../../i18n';
import {describeWingdropError} from '../../Wingdrop/wingdropErrors';
import {WINGDROP_SEND, type JobListItem} from '../types';

/**
 * Why a Wingdrop failed: the other device declined, did not answer, or could not be reached.
 * The job list leaves the error out, so it is read once for each failed drop on screen.
 */
export function useWingdropFailure(job: JobListItem): string | null {
	const failed = job.name === WINGDROP_SEND && job.status === 'failed';
	const {data} = useLibraryQuery(
		{type: 'jobs.info', input: {job_id: job.id}},
		{enabled: failed, staleTime: Infinity, retry: false}
	);
	if (!failed || !data?.error_message) return null;
	// Only the text names the device; nothing else in the job does.
	const text = data.error_message;
	const name =
		/Could not reach (.+?)\. Check that/.exec(text)?.[1] ??
		/The files were sent, but (.+?) did not confirm/.exec(text)?.[1] ??
		/(?:^|: )([^:]+?) (?:declined the files|did not answer in time|cancelled the drop|refused the offer|did not keep the files)/.exec(
			text
		)?.[1];
	return describeWingdropError(text, name ?? i18n.t('dialogs:wingdrop.otherDevice'));
}
