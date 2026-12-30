import type {JobResult} from './useWaitForJob';
import {i18n} from '../i18n';

export type FileOperationKind = 'copy' | 'move' | 'duplicate' | 'delete';

/**
 * How a file job ended, as the user should read it.
 *
 * A job that completes can still have failed or skipped items, so "completed"
 * alone never means every item arrived. `partial` covers those runs, and
 * `running` covers a job that outlived the wait: it was not lost, it is still
 * working in the background. `resultLost` covers a job that ended without
 * telling which of its items arrived.
 */
export type FileOperationStatus =
	'success' | 'partial' | 'failed' | 'cancelled' | 'running' | 'resultLost';

export interface FileOperationOutcome {
	status: FileOperationStatus;
	message: string;
	/** Per-item failure messages reported by the job, when it sent any. */
	details: string[];
	done: number;
	failed: number;
	skipped: number;
}

const PAST_TENSE: Record<FileOperationKind, string> = {
	copy: 'fileOperation.copied',
	move: 'fileOperation.moved',
	duplicate: 'fileOperation.duplicated',
	delete: 'fileOperation.deleted'
};

const NOUN: Record<FileOperationKind, string> = {
	copy: 'fileOperation.copy',
	move: 'fileOperation.move',
	duplicate: 'fileOperation.duplicate',
	delete: 'fileOperation.delete'
};

function pastTense(kind: FileOperationKind): string {
	return i18n.t(`common:${PAST_TENSE[kind]}`);
}

function items(count: number): string {
	return i18n.t('common:fileOperation.items', {count});
}

function counts(result: Extract<JobResult, {status: 'completed'}>) {
	const output = result.output;
	switch (output.type) {
		case 'FileCopy':
			return {
				done: output.data.copied_count,
				failed: output.data.failed_count ?? 0,
				skipped: output.data.skipped_count ?? 0,
				details: output.data.errors ?? []
			};
		case 'FileMove':
			return {
				done: output.data.moved_count,
				failed: output.data.failed_count,
				skipped: output.data.skipped_count ?? 0,
				details: output.data.errors ?? []
			};
		case 'FileDelete':
			return {
				done: output.data.deleted_count,
				failed: output.data.failed_count,
				skipped: 0,
				details: []
			};
		default:
			return null;
	}
}

export function summarizeFileOperation(
	kind: FileOperationKind,
	result: JobResult
): FileOperationOutcome {
	const empty = {details: [], done: 0, failed: 0, skipped: 0};

	switch (result.status) {
		case 'failed':
			return {
				...empty,
				status: 'failed',
				message: i18n.t('common:fileOperation.couldNot', {
					operation: i18n.t(`common:${NOUN[kind]}`),
					error: result.error
				})
			};
		case 'cancelled':
			return {
				...empty,
				status: 'cancelled',
				message:
					kind === 'delete'
						? i18n.t('common:fileOperation.deleteCancelled')
						: i18n.t('common:fileOperation.cancelled', {operation: pastTense(kind)})
			};
		case 'timeout':
			return {
				...empty,
				status: 'running',
				message: i18n.t('common:fileOperation.running', {
					operation: i18n.t(`common:${NOUN[kind]}`)
				})
			};
		case 'resultLost':
			return {
				...empty,
				status: 'resultLost',
				message: i18n.t('common:fileOperation.resultLost', {
					operation: i18n.t(`common:${NOUN[kind]}`)
				})
			};
		case 'completed':
			break;
	}

	const tally = counts(result);
	if (!tally || (tally.failed === 0 && tally.skipped === 0)) {
		return {
			...empty,
			...tally,
			details: [],
			status: 'success',
			message: tally
				? i18n.t('common:fileOperation.completed', {
						operation: pastTense(kind),
						items: items(tally.done)
					})
				: pastTense(kind)
		};
	}

	const parts = [i18n.t('common:fileOperation.completed', {
		operation: pastTense(kind),
		items: items(tally.done)
	})];
	if (tally.failed > 0) parts.push(i18n.t('common:fileOperation.failedCount', {count: tally.failed}));
	if (tally.skipped > 0) parts.push(i18n.t('common:fileOperation.skippedCount', {count: tally.skipped}));

	return {
		...tally,
		status: tally.done === 0 && tally.failed > 0 ? 'failed' : 'partial',
		message: parts.join(', ')
	};
}

/**
 * Merges the outcomes of several jobs started by one user action (duplicate
 * runs one copy job per item) into the single result the user sees.
 */
export function combineFileOperations(
	kind: FileOperationKind,
	outcomes: FileOperationOutcome[]
): FileOperationOutcome {
	if (outcomes.length === 1) return outcomes[0];

	const done = outcomes.reduce((sum, o) => sum + o.done, 0);
	const failed = outcomes.reduce(
		(sum, o) => sum + o.failed + (o.status === 'failed' && o.failed === 0 ? 1 : 0),
		0
	);
	const skipped = outcomes.reduce((sum, o) => sum + o.skipped, 0);
	const details = outcomes.flatMap((o) =>
		o.details.length > 0
			? o.details
			: o.status === 'failed'
				? [o.message]
				: []
	);
	const running = outcomes.some((o) => o.status === 'running');
	const cancelled = outcomes.some((o) => o.status === 'cancelled');
	const resultLost = outcomes.some((o) => o.status === 'resultLost');

	const parts = [i18n.t('common:fileOperation.completed', {
		operation: pastTense(kind),
		items: items(done)
	})];
	if (failed > 0) parts.push(i18n.t('common:fileOperation.failedCount', {count: failed}));
	if (skipped > 0) parts.push(i18n.t('common:fileOperation.skippedCount', {count: skipped}));
	if (running) parts.push(i18n.t('common:fileOperation.someRunning'));
	if (cancelled) parts.push(i18n.t('common:fileOperation.someCancelled'));
	if (resultLost) parts.push(i18n.t('common:fileOperation.someResultLost'));

	const clean = failed === 0 && skipped === 0 && !running && !cancelled && !resultLost;
	return {
		status: clean
			? 'success'
			: done === 0 && failed > 0 && !running && !resultLost
				? 'failed'
				: 'partial',
		message: parts.join(', '),
		details,
		done,
		failed,
		skipped
	};
}
