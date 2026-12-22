import {toast} from '@wingdrive/primitives';
import type {Device, ListLibraryDevicesInput, WingPath} from '@wingdrive/ts-client';
import {useCallback} from 'react';

import {describeWingdropError} from '../../../components/Wingdrop/wingdropErrors';
import {useLibraryMutation, useNormalizedQuery} from '../../../contexts/WingDriveContext';
import {useWaitForJob} from '../../../hooks/useWaitForJob';
import {useTranslation} from '../../../i18n';

// The receiver has five minutes to answer, then the transfer itself runs.
const WINGDROP_TIMEOUT_MS = 60 * 60 * 1000;

export type WingdropOutcome =
	| {status: 'completed'}
	| {status: 'cancelled'}
	/** The drop still runs, or its end was missed; the job list knows. */
	| {status: 'unknown'}
	| {status: 'failed'; error: string};

/** A drop on its way: the other device has to accept before any file is sent. */
export type WingdropStage = {jobId: string} & (
	| {status: 'waiting'}
	| {status: 'sending'; fraction: number}
);

/** Paired devices, and sending files to one of them with Wingdrop. */
export function useWingdrop() {
	const {t} = useTranslation('explorer');
	const send = useLibraryMutation('network.wingdrop.send');
	const cancelJob = useLibraryMutation('jobs.cancel');
	const waitForJob = useWaitForJob();
	const {data: devices} = useNormalizedQuery<ListLibraryDevicesInput, Device[]>({
		query: 'devices.list',
		input: {include_offline: true, include_details: false, show_paired: true},
		resourceType: 'device'
	});
	const paired = (devices ?? []).filter((d) => !d.is_current && d.is_paired);

	/** Offers `paths` to `device` and resolves once the drop ends. */
	const sendPaths = useCallback(
		async (
			device: Pick<Device, 'id' | 'name'>,
			paths: WingPath[],
			onStage?: (stage: WingdropStage) => void
		): Promise<WingdropOutcome> => {
			const failed = (error: unknown): WingdropOutcome => ({
				status: 'failed',
				error: describeWingdropError(error instanceof Error ? error.message : String(error), device.name)
			});
			try {
				const {result} = await waitForJob(
					() => send.mutateAsync({device_id: device.id, paths}),
					WINGDROP_TIMEOUT_MS,
					({jobId, progress, generic}) =>
						onStage?.(
							generic?.phase === 'Sending'
								? {jobId, status: 'sending', fraction: Math.min(Math.max(progress ?? 0, 0), 1)}
								: {jobId, status: 'waiting'}
						)
				);
				if (result.status === 'failed') return failed(result.error);
				if (result.status === 'timeout') return {status: 'unknown'};
				return {status: result.status};
			} catch (error) {
				return failed(error);
			}
		},
		[send, waitForJob]
	);

	/** Stops a drop this device sends. */
	const cancelSend = useCallback(
		async (jobId: string) => {
			try {
				const {success} = await cancelJob.mutateAsync({job_id: jobId});
				if (!success) toast.error(t('wingdrop.cancelFailed'));
			} catch {
				toast.error(t('wingdrop.cancelFailed'));
			}
		},
		[cancelJob, t]
	);

	/** Sends files, reporting each step in one toast that also cancels the drop. */
	const sendTo = useCallback(
		async (device: Pick<Device, 'id' | 'name'>, paths: WingPath[]) => {
			const {name} = device;
			const count = paths.length;
			const id = toast.info(t('wingdrop.offering', {name}), {duration: Infinity});
			let shown: WingdropStage['status'] | null = null;
			const outcome = await sendPaths(device, paths, (stage) => {
				if (stage.status === shown) return;
				shown = stage.status;
				toast.info(t(stage.status === 'waiting' ? 'wingdrop.waiting' : 'wingdrop.sending', {name, count}), {
					id,
					duration: Infinity,
					action: {label: t('wingdrop.cancel'), onClick: () => void cancelSend(stage.jobId)}
				});
			});
			// The explicit duration replaces the one that kept the progress toast open.
			if (outcome.status === 'failed') {
				toast.error(t('wingdrop.failed', {error: outcome.error}), {id, duration: 10_000});
			} else if (outcome.status === 'cancelled') toast.info(t('wingdrop.sendCancelled'), {id, duration: 4000});
			else if (outcome.status === 'unknown') toast.info(t('wingdrop.stillRunning', {name}), {id, duration: 8000});
			else toast.success(t('wingdrop.sent', {count, name}), {id, duration: 4000});
		},
		[cancelSend, sendPaths, t]
	);

	return {paired, sendPaths, cancelSend, sendTo};
}
