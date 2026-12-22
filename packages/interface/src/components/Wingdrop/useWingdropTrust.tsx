import {ShieldWarning} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {WingdropPeer} from '@wingdrive/ts-client';
import {useCallback, useState} from 'react';

import {useCoreMutation, useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';
import {i18n} from '../../i18n';
import {confirmDialog} from '../modals/ConfirmDialog';

/** What the user gives up by trusting a device; also shown next to the prompt's checkbox. */
export function TrustWarning({folder}: {folder?: string}) {
	return (
		<ul className="list-disc space-y-1.5 pl-4">
			<li>
				{folder
					? i18n.t('dialogs:wingdrop.trust.warnSavedIn', {folder})
					: i18n.t('dialogs:wingdrop.trust.warnSaved')}
			</li>
			<li>{i18n.t('dialogs:wingdrop.trust.warnAnyone')}</li>
			<li>{i18n.t('dialogs:wingdrop.trust.warnRevoke')}</li>
		</ul>
	);
}

/**
 * # Devices whose files are saved without asking
 *
 * Trust is one switch per paired device, off until you turn it on here. The daemon keeps
 * it with the pairing: the other device cannot set it, and unpairing removes it.
 */
export function useWingdropTrust() {
	const query = useCoreQuery({type: 'network.wingdrop.peers', input: null}, {retry: false});
	const config = useCoreQuery({type: 'config.app.get', input: null}).data?.wingdrop;
	const trust = useCoreMutation('network.wingdrop.trust');
	const [saving, setSaving] = useState<string | null>(null);
	const {refetch} = query;

	useEvent(
		[
			'WingdropTrustChanged',
			'DeviceConnected',
			'DeviceDisconnected',
			'ResourceChanged',
			'ResourceChangedBatch',
			'ResourceDeleted'
		],
		(event) => {
			const resource = event.ResourceChanged ?? event.ResourceChangedBatch ?? event.ResourceDeleted;
			if (!resource || resource.resource_type === 'device') void refetch();
		}
	);

	const mutateAsync = trust.mutateAsync;
	/** Changes the switch without asking. Resolves to whether the daemon took it. */
	const save = useCallback(
		async (deviceId: string, name: string, autoAccept: boolean) => {
			setSaving(deviceId);
			try {
				await mutateAsync({device_id: deviceId, auto_accept: autoAccept});
				await refetch();
				toast.success(
					i18n.t(autoAccept ? 'dialogs:wingdrop.trust.turnedOn' : 'dialogs:wingdrop.trust.turnedOff', {name})
				);
				return true;
			} catch (error) {
				toast.error(
					i18n.t('dialogs:wingdrop.trust.failed', {
						name,
						error: error instanceof Error ? error.message : String(error)
					})
				);
				return false;
			} finally {
				setSaving(null);
			}
		},
		[mutateAsync, refetch]
	);

	const folder = config?.effective_destination;
	/** Turns trust on after a warning, or off at once. */
	const setTrusted = useCallback(
		async (peer: Pick<WingdropPeer, 'device_id' | 'device_name'>, trusted: boolean) => {
			const {device_id: id, device_name: name} = peer;
			if (
				trusted &&
				!(await confirmDialog({
					title: i18n.t('dialogs:wingdrop.trust.confirmTitle', {name}),
					icon: <ShieldWarning size={20} weight="fill" className="text-status-warning shrink-0" />,
					body: <TrustWarning folder={folder} />,
					confirmLabel: i18n.t('dialogs:wingdrop.trust.confirm')
				}))
			) {
				return false;
			}
			return save(id, name, trusted);
		},
		[save, folder]
	);

	return {
		peers: query.data,
		isLoading: query.isLoading,
		error: query.error,
		refetch,
		/** False when offers are refused altogether, so trust has no effect. */
		receiving: config?.enabled ?? true,
		/** True when the global switch accepts from every paired device. */
		acceptsAll: config?.auto_accept ?? false,
		/** Device whose switch is being saved. */
		saving,
		save,
		setTrusted
	};
}
