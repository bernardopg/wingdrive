import {ArrowsClockwise, LinkBreak, PaperPlaneTilt, ShieldCheck, ShieldSlash, Trash, Warning} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {Device} from '@wingdrive/ts-client';
import type {MouseEvent} from 'react';

import {usePlatform} from '../../contexts/PlatformContext';
import {useWebContextMenuController} from '../../contexts/WebContextMenuContext';
import {useCoreMutation} from '../../contexts/WingDriveContext';
import type {ContextMenuItem} from '../../hooks/useContextMenu';
import {useTranslation} from '../../i18n';
import {useWingdrop} from '../../routes/explorer/hooks/useWingdrop';
import {confirmDialog} from '../modals/ConfirmDialog';
import {useWingdropTrust} from '../Wingdrop/useWingdropTrust';
import {pairAgain} from './pairAgain';
import {useDeviceHealth} from './useDeviceHealth';

/**
 * What you can do with another device: send it files, decide whether its files need your
 * answer, and end the pairing. The sidebar and the overview show the same menu.
 */
export function useDeviceActions() {
	const {t} = useTranslation('navigation');
	const platform = usePlatform();
	const webMenu = useWebContextMenuController();
	const {sendTo} = useWingdrop();
	const {peers, receiving, setTrusted} = useWingdropTrust();
	const {stateOf, callers} = useDeviceHealth();
	const revoke = useCoreMutation('network.device.revoke');

	const sendFiles = async (device: Device) => {
		try {
			const picked = await platform.openFilePickerDialog?.({
				title: t('devices.chooseFiles', {name: device.name}),
				multiple: true
			});
			const files = (Array.isArray(picked) ? picked : [picked]).filter((path) => !!path) as string[];
			if (files.length === 0) return;
			// The daemon resolves the `local` slug to this device.
			await sendTo(device, files.map((path) => ({Physical: {device_slug: 'local', path}})));
		} catch (error) {
			toast.error(t('devices.pickFailed', {error: error instanceof Error ? error.message : String(error)}));
		}
	};

	const endPairing = async (device: Device, removeFromLibrary: boolean) => {
		const {name} = device;
		const action = removeFromLibrary ? 'remove' : 'unpair';
		const confirmed = await confirmDialog({
			title: t(`devices.${action}Title`, {name}),
			icon: <Warning size={20} weight="fill" className="text-status-warning shrink-0" />,
			body: <p>{t(`devices.${action}Body`, {name})}</p>,
			confirmLabel: t(`devices.${action}`),
			danger: true
		});
		if (!confirmed) return;
		try {
			const {peer_notified} = await revoke.mutateAsync({
				device_id: device.id,
				remove_from_library: removeFromLibrary
			});
			const done = t(removeFromLibrary ? 'devices.removed' : 'devices.unpaired', {name});
			if (peer_notified || !device.is_paired) toast.success(done);
			else toast.warning({title: done, body: t('devices.peerNotTold', {name})});
		} catch (error) {
			toast.error(
				t('devices.revokeFailed', {name, error: error instanceof Error ? error.message : String(error)})
			);
		}
	};

	const items = (device: Device): ContextMenuItem[] => {
		if (device.is_current) return [];
		const menu: ContextMenuItem[] = [];
		const {needsPairing, isConnected} = stateOf(device);
		if (needsPairing) {
			menu.push({icon: ArrowsClockwise, label: t('devices.pairAgain'), onClick: () => pairAgain(device.name)});
		}
		if (device.is_paired && !needsPairing && platform.openFilePickerDialog) {
			menu.push({
				icon: PaperPlaneTilt,
				label: t(isConnected ? 'devices.sendFiles' : 'devices.sendFilesOffline'),
				disabled: !isConnected,
				onClick: () => void sendFiles(device)
			});
		}
		const peer = peers?.find(({device_id}) => device_id === device.id);
		if (peer?.auto_accept) {
			menu.push({
				icon: ShieldSlash,
				label: t('devices.askBeforeAccepting'),
				onClick: () => void setTrusted(peer, false)
			});
		} else if (peer && receiving && !needsPairing) {
			menu.push({
				icon: ShieldCheck,
				label: t('devices.acceptAutomatically'),
				onClick: () => void setTrusted(peer, true)
			});
		}
		if (menu.length > 0) menu.push({type: 'separator'});
		if (device.is_paired) {
			menu.push({icon: LinkBreak, label: t('devices.unpair'), onClick: () => void endPairing(device, false)});
		}
		menu.push({
			icon: Trash,
			label: t('devices.remove'),
			variant: 'danger',
			onClick: () => void endPairing(device, true)
		});
		return menu;
	};

	const show = async (device: Device, x: number, y: number) => {
		const menu = items(device);
		if (menu.length === 0) return;
		const native = (
			window as {__WINGDRIVE__?: {showContextMenu?(items: ContextMenuItem[], at: {x: number; y: number}): Promise<void>}}
		).__WINGDRIVE__?.showContextMenu;
		if (native) await native(menu, {x, y});
		else webMenu?.show(menu, x, y);
	};

	return {
		stateOf,
		callers,
		/** For `onContextMenu`: opens the menu at the pointer. */
		onContextMenu: (device: Device) => (event: MouseEvent) => {
			event.preventDefault();
			event.stopPropagation();
			void show(device, event.clientX, event.clientY);
		},
		/** For a button's `onClick`: opens the menu under the button, for the keyboard too. */
		onMenuButton: (device: Device) => (event: MouseEvent<HTMLElement>) => {
			event.stopPropagation();
			const {left, bottom} = event.currentTarget.getBoundingClientRect();
			void show(device, left, bottom);
		}
	};
}
