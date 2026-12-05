import {
	Database,
	EyeSlash,
	Eye,
	Gauge,
	EjectSimple
} from '@phosphor-icons/react';
import type { Volume } from '@wingdrive/ts-client';
import {
	useContextMenu,
	type ContextMenuItem,
	type ContextMenuResult
} from '../../../hooks/useContextMenu';
import { toast } from '@wingdrive/primitives';
import { useLibraryMutation } from '../../../contexts/WingDriveContext';
import {useTranslation} from '../../../i18n';
import { useSidebarNavigate } from '../../TabManager/useSidebarNavigate';

/** Whether a volume offers Eject: a mounted external drive (USB, SD card, removable disk). */
export function canEject(volume: Volume) {
	return volume.mount_type === 'External' && volume.is_mounted === true;
}

/**
 * Ejects a volume: unmounts it and, for a removable drive, powers it off so it can be pulled
 * out. Says so either way, and leaves a tab that was showing the drive.
 */
export function useEjectVolume() {
	const { t } = useTranslation('navigation');
	const ejectVolume = useLibraryMutation('volumes.eject');
	const navigate = useSidebarNavigate();

	return async (volume: Volume) => {
		const name = volume.display_name || volume.name;
		try {
			const result = await ejectVolume.mutateAsync({ fingerprint: volume.fingerprint });
			if (!result.success) {
				toast.error(t('drives.ejectFailed', { name, error: result.message ?? '' }));
				return;
			}
			toast.success(t('drives.ejected', { name }));
			const mount = volume.mount_point;
			if (mount && decodeURIComponent(window.location.href).includes(mount)) navigate('/');
		} catch (error) {
			toast.error(t('drives.ejectFailed', { name, error: String(error) }));
		}
	};
}

interface UseVolumeContextMenuOptions {
	volume: Volume;
}

/**
 * Provides context menu functionality for volume items.
 *
 * Menu items include:
 * - Track Volume: Add volume to library tracking
 * - Untrack Volume: Remove volume from library tracking
 * - Speed Test: Test read/write performance
 * - Index Volume: Trigger full volume indexing
 * - Eject Volume: Safely eject removable media
 */
export function useVolumeContextMenu({
	volume
}: UseVolumeContextMenuOptions): ContextMenuResult {
const {t} = useTranslation('navigation');
	const trackVolume = useLibraryMutation('volumes.track');
	const untrackVolume = useLibraryMutation('volumes.untrack');
	const speedTestVolume = useLibraryMutation('volumes.speed_test');
	const indexVolume = useLibraryMutation('volumes.index');
	const eject = useEjectVolume();

	const items: ContextMenuItem[] = [
		{
			icon: Eye,
			label: t('contextMenu.trackVolume'),
			onClick: async () => {
				try {
					await trackVolume.mutateAsync({
						fingerprint: volume.fingerprint,
						display_name: null
					});
				} catch (err) {
					console.error('Failed to track volume:', err);
				}
			},
			condition: () => !volume.is_tracked
		},
		{
			icon: EyeSlash,
			label: t('contextMenu.untrackVolume'),
			onClick: async () => {
				try {
					await untrackVolume.mutateAsync({
						volume_id: volume.id
					});
				} catch (err) {
					console.error('Failed to untrack volume:', err);
				}
			},
			variant: 'danger' as const,
			condition: () => volume.is_tracked
		},
		{ type: 'separator' },
		{
			icon: Database,
			label: t('contextMenu.indexVolume'),
			onClick: async () => {
				try {
					const result = await indexVolume.mutateAsync({
						fingerprint: volume.fingerprint,
						scope: 'Recursive'
					});
					console.log('Volume indexed:', result.message);
				} catch (err) {
					console.error('Failed to index volume:', err);
				}
			},
			condition: () => volume.is_mounted === true
		},
		{
			icon: Gauge,
			label: t('contextMenu.speedTest'),
			onClick: async () => {
				try {
					const result = await speedTestVolume.mutateAsync({
						fingerprint: volume.fingerprint
					});
					console.log(
						'Speed test complete:',
						result.read_speed_mbps,
						'MB/s read,',
						result.write_speed_mbps,
						'MB/s write'
					);
				} catch (err) {
					console.error('Failed to run speed test:', err);
				}
			},
			condition: () => volume.is_mounted === true
		},
		{
			icon: EjectSimple,
			label: t('contextMenu.eject'),
			onClick: () => eject(volume),
			condition: () => canEject(volume)
		}
	];

	return useContextMenu({ items });
}
