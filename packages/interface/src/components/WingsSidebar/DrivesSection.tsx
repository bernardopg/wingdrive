import {HardDrive, Usb} from '@phosphor-icons/react';
import {toast} from '@wingdrive/primitives';
import type {UnmountedDrive} from '@wingdrive/ts-client';
import {useState} from 'react';
import {useCoreMutation, useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';
import {useTranslation} from '../../i18n';
import {formatBytes} from '../../routes/explorer/utils';
import {explorerUrlForDirectory} from '../TabManager/LaunchRequestSync';
import {useSidebarNavigate} from '../TabManager/useSidebarNavigate';

/** The name a file manager gives a drive: its label, or its size ("512 GB Volume"). */
export function driveName(drive: UnmountedDrive, unnamed: (size: string) => string) {
	return drive.label?.trim() || unnamed(formatBytes(drive.size));
}

/**
 * Drives that are plugged in but not mounted (a USB stick or SD card when automatic mounting is
 * off, a second internal disk), shown under Volumes. A click mounts the drive and opens it.
 */
export function DrivesSection() {
	const {t} = useTranslation('navigation');
	const navigate = useSidebarNavigate();
	const drives = useCoreQuery({type: 'volumes.drives', input: {}});
	const mount = useCoreMutation('volumes.mount');
	const [mounting, setMounting] = useState<string | null>(null);

	// The daemon announces each plug, pull, mount and unmount.
	useEvent('DrivesChanged', () => {
		void drives.refetch();
	});

	const list = drives.data?.drives ?? [];
	if (list.length === 0) return null;

	const open = async (drive: UnmountedDrive, name: string) => {
		setMounting(drive.device);
		try {
			const result = await mount.mutateAsync({device: drive.device});
			void drives.refetch();
			navigate(explorerUrlForDirectory(result.mount_point));
		} catch (error) {
			toast.error(t('drives.mountFailed', {name, error: String(error)}));
		} finally {
			setMounting(null);
		}
	};

	return (
		<div className="space-y-0.5">
			{list.map((drive) => {
				const name = driveName(drive, (size) => t('drives.unnamed', {size}));
				const Icon = drive.removable ? Usb : HardDrive;
				const busy = mounting === drive.device;
				return (
					<button
						key={drive.device}
						type="button"
						disabled={busy}
						className="text-sidebar-ink-dull hover:bg-sidebar-selected/40 hover:text-sidebar-ink flex w-full items-center gap-2 rounded-md px-2 py-1 text-left text-sm font-medium disabled:cursor-wait"
						title={`${t('drives.mountNamed', {name})}\n${drive.device} · ${drive.file_system} · ${formatBytes(drive.size)}`}
						onClick={() => void open(drive, name)}
					>
						<Icon className="text-sidebar-ink-faint size-4 shrink-0" weight="bold" />
						<span className="truncate text-sidebar-ink-dull">{busy ? t('drives.mounting', {name}) : name}</span>
					</button>
				);
			})}
		</div>
	);
}
