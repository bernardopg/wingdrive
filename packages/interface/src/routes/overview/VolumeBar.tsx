import {ArrowDown, ArrowUp, DotsThree, EyeSlash} from '@phosphor-icons/react';
import type {Volume} from '@wingdrive/ts-client';
import {CircleButton} from '@wingdrive/primitives';
import {motion} from 'framer-motion';
import {useEffect, useId, useState} from 'react';
import {useVolumeContextMenu} from '../../components/WingsSidebar/hooks/useVolumeContextMenu';
import {
	useWingDriveClient
} from '../../contexts/WingDriveContext';
import {useVolumeIndexingStore} from '../../stores/volumeIndexingStore';
import {formatBytes, getVolumeIcon} from './DevicePanel';
import {useTranslation} from '../../i18n';
import { ThemedIcon } from '../../components/ThemedIcon';
import {useVolumeClassLabel, VolumeClass} from './VolumeClass';

interface VolumeBarProps {
	volume: Volume;
	index: number;
	/** Whether the volume belongs to the device this interface runs on. */
	isLocal: boolean;
}

interface IndexingProgress {
	filesIndexed: number;
	bytesIndexed: number;
	percentage: number;
	rate: number;
}

export function VolumeBar({volume, index, isLocal}: VolumeBarProps) {
	const {t} = useTranslation('navigation');
	const classLabel = useVolumeClassLabel(volume);
	const classId = useId();
	const [showClass, setShowClass] = useState(false);
	const [indexingProgress, setIndexingProgress] =
		useState<IndexingProgress | null>(null);
	const client = useWingDriveClient();

	const contextMenu = useVolumeContextMenu({volume: volume as any});

	// Subscribe to job events for this volume
	useEffect(() => {
		if (!client) return;

		let unsubscribe: (() => void) | undefined;
		let isCancelled = false;

		const handleEvent = (event: any) => {
			const eventType = Object.keys(event)[0];

			// Client-side filter: only handle job events
			if (
				![
					'JobProgress',
					'JobCompleted',
					'JobFailed',
					'JobCancelled'
				].includes(eventType)
			) {
				return; // Skip unwanted events
			}

			if ('JobProgress' in event) {
				const progressData = event.JobProgress;
				if (!progressData) return;

				// Read the current job ID from store (avoids stale closure)
				const currentJobId = useVolumeIndexingStore
					.getState()
					.getJobId(volume.fingerprint);

				// Only handle progress for this volume's job
				if (progressData.job_id !== currentJobId) return;

				const generic = progressData.generic_progress;
				if (!generic) return;

				setIndexingProgress({
					filesIndexed: generic.completion?.completed || 0,
					bytesIndexed: generic.completion?.bytes_completed || 0,
					percentage: generic.percentage || 0,
					rate: generic.performance?.rate || 0
				});
			} else if (
				'JobCompleted' in event ||
				'JobFailed' in event ||
				'JobCancelled' in event
			) {
				const eventJobId =
					event.JobCompleted?.job_id ||
					event.JobFailed?.job_id ||
					event.JobCancelled?.job_id;

				const currentJobId = useVolumeIndexingStore
					.getState()
					.getJobId(volume.fingerprint);

				if (eventJobId === currentJobId) {
					setIndexingProgress(null);
				}
			}
		};

		const filter = {
			event_types: [
				'JobProgress',
				'JobCompleted',
				'JobFailed',
				'JobCancelled'
			],
			// Ensure unique subscription key to prevent multiplexing with resource subscriptions
			resource_type: undefined,
			path_scope: undefined,
			library_id: undefined
		};

		client.subscribeFiltered(filter, handleEvent).then((unsub) => {
			if (isCancelled) {
				unsub();
			} else {
				unsubscribe = unsub;
			}
		});

		return () => {
			isCancelled = true;
			unsubscribe?.();
		};
	}, [client, volume.fingerprint]);

	if (!volume.total_capacity) {
		return null;
	}

	const totalCapacity = volume.total_capacity;
	const availableBytes = volume.available_space || 0;
	const usedBytes = totalCapacity - availableBytes;

	const uniqueBytes = (volume as any).unique_bytes ?? Math.floor(usedBytes * 0.7);
	const duplicateBytes = usedBytes - uniqueBytes;

	const uniquePercent = (uniqueBytes / totalCapacity) * 100;
	const duplicatePercent = (duplicateBytes / totalCapacity) * 100;

	// Helper to filter out unknown values
	const filterUnknown = (value: string | null): string | null => {
		if (!value || value.toLowerCase() === 'unknown') return null;
		return value;
	};

	// Convert enum values to strings for safe rendering
	const fileSystem = filterUnknown(
		volume.file_system
			? typeof volume.file_system === 'string'
				? volume.file_system
				: (volume.file_system as any)?.Other ||
					JSON.stringify(volume.file_system)
			: null
	);

	const iconSrc = getVolumeIcon(volume.volume_type, volume.name);
	const volumeTypeStr = filterUnknown(
		typeof volume.volume_type === 'string'
			? volume.volume_type
			: (volume.volume_type as any)?.Other ||
					JSON.stringify(volume.volume_type)
	);

	return (
		<motion.div
			initial={{opacity: 0, y: 10}}
			animate={{opacity: 1, y: 0}}
			transition={{delay: index * 0.05}}
			className="bg-app-box border-app-line/50 overflow-hidden rounded-lg border"
			onContextMenu={contextMenu.show}
		>
			{/* Top row: Info - fixed height */}
			<div className="flex h-[64px] items-center gap-3 px-3">
				{/* Icon */}
				<ThemedIcon
					src={iconSrc}
					alt={volumeTypeStr ?? undefined}
					className="size-10 flex-shrink-0 opacity-80"
				/>

				{/* Name, actions, and badges */}
				<div className="min-w-0 flex-1">
					<div className="mb-1.5 flex items-center gap-2">
						<span className="text-ink truncate text-sm font-semibold">
							{volume.display_name || volume.name}
						</span>
						{!volume.is_tracked && (
							<EyeSlash
								size={14}
								weight="bold"
								className="text-symbol/50"
							/>
						)}
					</div>

					{/* Badges under name - fixed height */}
					<div className="text-ink-dull flex h-[18px] items-center gap-1.5 text-[10px]">
						{fileSystem && (
							<span className="bg-app-box border-app-line rounded border px-1.5 py-0.5">
								{fileSystem}
							</span>
						)}
						{/* A provider does not say what holds its data. */}
						{!volume.cloud_identifier && (
							<button
								type="button"
								aria-expanded={showClass}
								aria-controls={classId}
								onClick={() => setShowClass((shown) => !shown)}
								className="bg-app-box border-app-line hover:bg-app-hover flex-shrink-0 rounded border px-1.5 py-0.5"
							>
								{classLabel}
							</button>
						)}
						{volumeTypeStr && (
							<span className="bg-app-box border-app-line truncate rounded border px-1.5 py-0.5">
								{t(`volumes.types.${volumeTypeStr}`, {defaultValue: volumeTypeStr})}
							</span>
						)}
						{indexingProgress ? (
							<span className="bg-accent/20 border-accent/30 text-link truncate rounded border px-1.5 py-0.5 font-medium">
								{t('volumes.files', {count: indexingProgress.filesIndexed, formattedCount: indexingProgress.filesIndexed.toLocaleString()})}
								{indexingProgress.rate > 0 && (
									<span className="text-link/80 ml-1">
										({Math.round(indexingProgress.rate)}/s)
									</span>
								)}
							</span>
						) : (
							volume.total_files != null && (
								<span className="bg-accent/10 border-accent/20 text-link truncate rounded border px-1.5 py-0.5">
									{t('volumes.files', {count: volume.total_files, formattedCount: volume.total_files.toLocaleString()})}
								</span>
							)
						)}
					</div>
				</div>

				{/* Capacity info - fixed 3-row layout */}
				<div className="flex h-[48px] flex-shrink-0 flex-col justify-between text-right">
					<div className="text-ink text-sm font-medium">
						{formatBytes(totalCapacity)}
					</div>
					<div className="text-ink-dull text-[10px]">
						{t('volumes.free', {size: formatBytes(availableBytes)})}
					</div>
					<div className="text-ink-faint flex h-3.5 items-center justify-end gap-1.5 text-[10px]">
						{volume.read_speed_mbps && (
							<span className="flex items-center gap-0.5">
								<ArrowDown size={10} weight="bold" className="text-symbol" />
								{volume.read_speed_mbps}MB/s
							</span>
						)}
						{volume.write_speed_mbps && (
							<span className="flex items-center gap-0.5">
								<ArrowUp size={10} weight="bold" className="text-symbol" />
								{volume.write_speed_mbps}MB/s
							</span>
						)}
					</div>
				</div>

				{/* Three dots button - far right */}
				<CircleButton
					icon={DotsThree}
					onClick={(e) => {
						e.stopPropagation();
						contextMenu.show(e);
					}}
					title={t('volumes.actions')}
				/>
			</div>

			{showClass && <VolumeClass id={classId} volume={volume} isLocal={isLocal} />}

			{/* Bottom: Full-width capacity bar with padding */}
			<div className="px-3 pb-3 pt-1">
				<div className="bg-app border-app-line relative h-8 overflow-hidden rounded-md border">
					{/* Base capacity visualization */}
					<div className="flex h-full">
						<motion.div
							initial={{width: 0}}
							animate={{width: `${uniquePercent}%`}}
							transition={{
								duration: 1,
								ease: 'easeOut',
								delay: index * 0.05
							}}
							className="bg-accent border-accent-deep border-r"
							title={t('volumes.uniqueTitle', {size: formatBytes(uniqueBytes), percent: uniquePercent.toFixed(1)})}
						/>
						<motion.div
							initial={{width: 0}}
							animate={{width: `${duplicatePercent}%`}}
							transition={{
								duration: 1,
								ease: 'easeOut',
								delay: index * 0.05 + 0.2
							}}
							className="bg-accent/60"
							style={{
								backgroundImage:
									'repeating-linear-gradient(45deg, transparent, transparent 4px, color-mix(in srgb, var(--color-accent-ink) 10%, transparent) 4px, color-mix(in srgb, var(--color-accent-ink) 10%, transparent) 8px)'
							}}
							title={t('volumes.duplicateTitle', {size: formatBytes(duplicateBytes), percent: duplicatePercent.toFixed(1)})}
						/>
					</div>

					{/* Indexing progress overlay */}
					{indexingProgress && (
						<motion.div
							initial={{width: 0}}
							animate={{
								width: `${(indexingProgress.bytesIndexed / totalCapacity) * 100}%`
							}}
							transition={{duration: 0.3, ease: 'easeOut'}}
							className="bg-accent-deep border-accent-deep absolute inset-y-0 left-0 border-r-2"
							title={t('volumes.indexingTitle', {indexed: formatBytes(indexingProgress.bytesIndexed), total: formatBytes(totalCapacity), percent: (indexingProgress.percentage * 100).toFixed(1)})}
						>
							{/* Animated shimmer effect */}
							<div
								className="absolute inset-0 opacity-30"
								style={{
									backgroundImage:
										'linear-gradient(90deg, transparent 0%, color-mix(in srgb, var(--color-accent-ink) 40%, transparent) 50%, transparent 100%)',
									backgroundSize: '200% 100%',
									animation: 'shimmer 2s infinite'
								}}
							/>
						</motion.div>
					)}

					{/* Center label showing indexing status */}
					{indexingProgress && (
						<div className="absolute inset-0 flex items-center justify-center">
							<span className="text-ink text-xs font-medium drop-shadow-lg">
								{t('common.indexing')}:{' '}
								{(indexingProgress.percentage * 100).toFixed(1)}
								%
								<span className="text-ink-dull ml-2">
									{formatBytes(indexingProgress.bytesIndexed)}{' '}
									/ {formatBytes(totalCapacity)}
								</span>
							</span>
						</div>
					)}
				</div>
			</div>
		</motion.div>
	);
}
