import {Eject, EyeSlash} from '@phosphor-icons/react';
import {getVolumeIcon, useNormalizedQuery} from '@wingdrive/ts-client';
import type {Device, Volume} from '@wingdrive/ts-client';
import {SortableDynamicList} from './SortableDynamicList';
import {GroupHeader} from './GroupHeader';
import {WingItem} from './WingItem';
import {canEject, useEjectVolume, useVolumeContextMenu} from './hooks/useVolumeContextMenu';
import {DrivesSection} from './DrivesSection';
import {NetworkSection} from './NetworkSection';
import {useTranslation} from '../../i18n';

interface VolumesGroupProps {
	groupId: string;
	isCollapsed: boolean;
	onToggle: () => void;
	/** Filter to show tracked, untracked, or all volumes (default: "All") */
	filter?: 'TrackedOnly' | 'UntrackedOnly' | 'All';
	sortableAttributes?: any;
	sortableListeners?: any;
}

// Helper to render volume status indicator
const getVolumeIndicator = (volume: Volume) => (
	<>
		{!volume.is_tracked && (
			<EyeSlash
				size={14}
				weight="bold"
				className="text-sidebar-symbol/50"
			/>
		)}
	</>
);

// Component for individual volume items with context menu
function VolumeItem({volume, index, volumesLength, devices}: {volume: Volume; index: number; volumesLength: number; devices: Device[]}) {
	const {t} = useTranslation('navigation');
	const contextMenu = useVolumeContextMenu({volume});
	const eject = useEjectVolume();
	const name = volume.display_name || volume.name;

	// Look up the device by ID to get the slug (not the UUID)
	const device = devices.find((d) => d.id === volume.device_id);
	const deviceSlug = device?.slug;

	return (
		<WingItem
			key={volume.id}
			item={
				{
					id: volume.id,
					item_type: {
						Volume: {
							volume_id: volume.id,
							name: volume.display_name || volume.name
						}
					}
				} as any
			}
			volumeData={deviceSlug ? {
				device_slug: deviceSlug,
				mount_path: volume.mount_point || '/'
			} : undefined}
			rightComponent={getVolumeIndicator(volume)}
			customIcon={getVolumeIcon(volume as any)}
			allowInsertion={false}
			isLastItem={index === volumesLength - 1}
			onContextMenu={contextMenu.show}
			rightAction={
				canEject(volume) ? (
					<button
						type="button"
						aria-label={t('drives.ejectNamed', {name})}
						title={t('contextMenu.eject')}
						className="group/icon shrink-0 rounded-md p-1"
						onClick={() => void eject(volume)}
					>
						<Eject className="text-sidebar-symbol group-hover/icon:text-sidebar-ink size-3.5" weight="bold" />
					</button>
				) : undefined
			}
		/>
	);
}

export function VolumesGroup({
	groupId,
	isCollapsed,
	onToggle,
	filter = 'All',
	sortableAttributes,
	sortableListeners
}: VolumesGroupProps) {
const {t} = useTranslation('navigation');
	const {data: volumesData} = useNormalizedQuery({
		query: 'volumes.list',
		input: {filter},
		resourceType: 'volume'
	});

	const {data: devicesData} = useNormalizedQuery({
		query: 'devices.list',
		input: {include_offline: true, include_details: false},
		resourceType: 'device'
	});

	const volumes: Volume[] = volumesData?.volumes || [];
	const devices: Device[] = (devicesData as Device[]) ?? [];

	return (
		<div>
			<GroupHeader
				label={t('sidebar.volumes')}
				isCollapsed={isCollapsed}
				onToggle={onToggle}
				sortableAttributes={sortableAttributes}
				sortableListeners={sortableListeners}
			/>

			{/* Volumes List */}
			{!isCollapsed && (
				<div className="space-y-0.5">
					{volumes.length === 0 ? (
						<div className="text-ink-faint px-2 py-1 text-xs">
					{t('volumes.empty')}
						</div>
					) : (
						<SortableDynamicList groupId={groupId} items={volumes} label={(volume) => volume.display_name || volume.name}>
						{(volume, index) => (
							<VolumeItem
								key={volume.id}
								volume={volume}
								index={index}
								volumesLength={volumes.length}
								devices={devices}
							/>
						)}
						</SortableDynamicList>
					)}
					<DrivesSection />
					<NetworkSection groupId={groupId} />
				</div>
			)}
		</div>
	);
}
