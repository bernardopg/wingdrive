import { LocalizedText as Text } from "../../../i18n/LocalizedText";
import React, { useState, useEffect } from "react";
import { useTranslation } from "react-i18next";
import { useRouter } from "expo-router";
import { View, Image, ScrollView, Pressable, Modal } from "react-native";
import DatabaseIcon from "@wingdrive/assets/icons/Database.webp";
import DriveAmazonS3Icon from "@wingdrive/assets/icons/Drive-AmazonS3.webp";
import DriveDropboxIcon from "@wingdrive/assets/icons/Drive-Dropbox.webp";
import DriveGoogleDriveIcon from "@wingdrive/assets/icons/Drive-GoogleDrive.webp";
import DriveIcon from "@wingdrive/assets/icons/Drive.webp";
import HDDIcon from "@wingdrive/assets/icons/HDD.webp";
import LocationIcon from "@wingdrive/assets/icons/Location.webp";
import ServerIcon from "@wingdrive/assets/icons/Server.webp";
import type {
	ConnectionMethod,
	Device,
	JobListItem,
	Location,
	Volume,
} from "@wingdrive/ts-client";
import { getDeviceIcon, readJobEnd, type EventVariant } from "@wingdrive/ts-client";
import { useNormalizedQuery, useLibraryAction, useWingDriveClient } from "../../../client";
import { Backdrop } from "../../../components/Backdrop";
import { StatusIndicator } from "../../../components/StatusIndicator";
import { explorerPathHref } from "../../explorer/explorerRoute";
import { useNetworkPeers, type PeerWithStatus } from "../../network/useNetworkPeers";
import { deviceHref } from "../../network/usePeerActions";
import { useVolumeIndexingStore } from "../../../stores";
import { imageSource } from "../../../utils/imageSource";
import { fileSystemLabel, volumeTypeLabel } from "./volumeLabels";
import { VolumeClass } from "./VolumeClass";
import { classSource, DISK_TYPE_LABELS, volumeClass } from "./diskType";
import type { Event } from "@wingdrive/ts-client/generated/types";
import { groupDeviceStorage, volumeIndexingUpdate, volumeUsage, type IndexingProgress } from "./deviceStorage";
import { formatBytes } from "../../../utils/formatBytes";


function getVolumeIcon(volumeType: any, name?: string): any {
	const volumeTypeStr =
		typeof volumeType === "string"
			? volumeType
			: volumeType?.Other || JSON.stringify(volumeType);

	if (name?.includes("S3")) return DriveAmazonS3Icon;
	if (name?.includes("Google")) return DriveGoogleDriveIcon;
	if (name?.includes("Dropbox")) return DriveDropboxIcon;

	if (volumeTypeStr === "Cloud") return DriveIcon;
	if (volumeTypeStr === "Network") return ServerIcon;
	if (volumeTypeStr === "Virtual") return DatabaseIcon;
	return HDDIcon;
}

export function DevicePanel() {
	// Fetch all volumes
	const { data: volumesData, isLoading: volumesLoading } = useNormalizedQuery({
		query: "volumes.list",
		input: { filter: "All" },
		resourceType: "volume",
	});

	// Fetch all devices
	const { data: devicesData, isLoading: devicesLoading } = useNormalizedQuery({
		query: "devices.list",
		input: { include_offline: true, include_details: false },
		resourceType: "device",
	});

	const { peers } = useNetworkPeers();

	// Fetch all locations
	const { data: locationsData, isLoading: locationsLoading } =
		useNormalizedQuery({
			query: "locations.list",
			input: null,
			resourceType: "location",
		});

	// TODO: Get jobs when mobile supports it
	const allJobs: JobListItem[] = [];

	if (volumesLoading || devicesLoading || locationsLoading) {
		return (
			<View className="bg-app-box border border-app-line rounded-xl overflow-hidden mb-6">
				<View className="px-6 py-4 border-b border-app-line">
					<Text className="text-base font-semibold text-ink">
						Storage Volumes
					</Text>
					<Text className="text-sm text-ink-dull mt-1">
						Loading volumes...
					</Text>
				</View>
			</View>
		);
	}

	const volumes = volumesData?.volumes || [];
	const devices = devicesData || [];
	const locations = locationsData?.locations || [];

	const { volumesByDevice, locationsByDeviceSlug, jobsByDevice } = groupDeviceStorage(volumes, locations, allJobs);

	return (
		<View className="mb-6">

			{devices.map((device: Device) => {
				const deviceVolumes = volumesByDevice.get(device.id) || [];
				const deviceJobs = jobsByDevice.get(device.id) || [];
				const deviceLocations = locationsByDeviceSlug.get(device.slug) || [];

				return (
					<DeviceCard
						key={device.id}
						device={device}
						peer={peers.find(({ id }) => id === device.id)}
						volumes={deviceVolumes}
						jobs={deviceJobs}
						locations={deviceLocations}
					/>
				);
			})}

			{devices.length === 0 && (
				<View className="border border-app-line/30 rounded-xl overflow-hidden">
					<View className="py-12 items-center">
						<Text className="text-4xl opacity-20 mb-3">💾</Text>
						<Text className="text-sm text-ink-faint">No devices detected</Text>
						<Text className="text-xs text-ink-faint mt-1">
							Pair a device to get started
						</Text>
					</View>
				</View>
			)}
		</View>
	);
}

interface ConnectionBadgeProps {
	method: ConnectionMethod;
}

function ConnectionBadge({ method }: ConnectionBadgeProps) {
	const labels = {
		LocalNetwork: "Local",
		DirectInternet: "Direct",
		RelayProxy: "Relay",
		Tailscale: "Tailscale",
	} satisfies Record<ConnectionMethod, string>;

	return (
		<View className="flex-row items-center gap-1.5">
			<View className="w-2 h-2 rounded-full bg-ink-dull" />
			<Text className="text-ink-dull text-xs font-medium">{labels[method]}</Text>
		</View>
	);
}

interface DeviceCardProps {
	device?: Device;
	/** The state of the device; absent until it is read */
	peer?: PeerWithStatus;
	volumes: Volume[];
	jobs: JobListItem[];
	locations: Location[];
}

function DeviceCard({
	device,
	peer,
	volumes,
	jobs,
	locations,
}: DeviceCardProps) {
	const { t } = useTranslation("common");
	const router = useRouter();
	const deviceName = device?.name || "Unknown Device";
	const status = peer && { severity: peer.status.severity, label: t(peer.status.key, { ...peer.status.values }) };
	const connection = peer?.paired?.connectionMethod;
	const deviceIconSrc = device ? getDeviceIcon(device) : null;

	const cpuInfo = device?.cpu_model
		? `${device.cpu_model}${device.cpu_cores_physical ? ` • ${device.cpu_cores_physical}C` : ""}`
		: null;
	const ramInfo = device?.memory_total_bytes
		? formatBytes(device.memory_total_bytes)
		: null;

	const activeJobs = jobs.filter(
		(j) => j.status === "running" || j.status === "paused"
	);

	return (
		<View className="border border-app-line/30 mb-6 rounded-xl overflow-hidden">
			{/* Device Header */}
			<Pressable
				accessibilityRole="button"
				accessibilityLabel={status ? `${deviceName}, ${status.label}` : deviceName}
				accessibilityHint={t("Opens the device details")}
				disabled={!device}
				onPress={() => device && router.push(deviceHref(device.id))}
				className="border-b border-app-line/30 px-6 py-4 active:opacity-70"
			>
				<View className="flex-row items-center gap-4">
					{/* Left: Device icon and name */}
					<View className="flex-1 flex-row items-center gap-3">
						{deviceIconSrc ? (
							<Image
								source={imageSource(deviceIconSrc)}
								className="w-8 h-8 opacity-80"
								style={{ resizeMode: "contain" }}
							/>
						) : (
							<Text className="text-2xl">💻</Text>
						)}
						<View className="flex-1">
							<View className="flex-row items-center gap-2">
								<Text className="text-ink text-base font-semibold shrink" numberOfLines={1}>
									{deviceName}
								</Text>
								{connection && <ConnectionBadge method={connection} />}
							</View>
							<View className="flex-row items-center gap-1.5">
								{status && <StatusIndicator {...status} iconOnly size={14} />}
								<Text className="text-ink-dull text-sm">
									{volumes.length} {volumes.length === 1 ? "volume" : "volumes"}
									{status && status.severity !== "ok" && ` • ${status.label}`}
								</Text>
							</View>
						</View>
					</View>

					{/* Right: Hardware specs */}
					<View className="gap-1.5">
						{cpuInfo && (
							<Text className="text-ink text-right text-xs font-medium">
								{device?.cpu_model || "CPU"}
							</Text>
						)}
						<View className="flex-row items-center justify-end gap-3">
							{device?.cpu_cores_physical && (
								<View className="flex-row items-center gap-1">
									<Text className="text-ink-dull text-[11px]">
										{Math.max(
											device.cpu_cores_physical || 0,
											device.cpu_cores_logical || 0
										)}C
									</Text>
								</View>
							)}
							{ramInfo && (
								<View className="flex-row items-center gap-1">
									<Text className="text-ink-dull text-[11px]">{ramInfo}</Text>
								</View>
							)}
						</View>
					</View>
				</View>
			</Pressable>

			{/* Active Jobs Section */}
			{activeJobs.length > 0 && (
				<View className="border-b border-app-line/30 px-3 py-3 gap-2">
					{/* TODO: Add JobCard component when ported */}
					<Text className="text-ink-dull text-xs">
						{activeJobs.length} active {activeJobs.length === 1 ? "job" : "jobs"}
					</Text>
				</View>
			)}

			{/* Locations for this device */}
			{locations.length > 0 && (
				<LocationsScroller locations={locations} />
			)}

			{/* Volumes for this device */}
			<View className="px-3 py-3 gap-3">
				{volumes.length > 0 ? (
					volumes.map((volume, idx) => (
						<VolumeBar key={volume.id} volume={volume} index={idx} isLocal={device?.is_current ?? false} />
					))
				) : (
					<View className="py-8 items-center justify-center">
						<Text className="text-xs text-ink-faint">No volumes</Text>
					</View>
				)}
			</View>
		</View>
	);
}

function LocationsScroller({ locations }: { locations: Location[] }) {
	const router = useRouter();
	return (
		<View className="border-b border-app-line/30 px-3 py-3">
			<ScrollView horizontal showsHorizontalScrollIndicator={false} className="gap-2">
				{locations.map((location) => (
					<Pressable
						key={location.id}
						accessibilityRole="button"
						onPress={() => router.push(explorerPathHref(location.wing_path, location.name))}
						className="min-w-[80px] items-center gap-2 p-1 rounded-lg active:bg-app-box"
					>
						<View className="p-2">
							<Image
								source={LocationIcon}
								className="w-12 h-12 opacity-80"
								style={{ resizeMode: "contain" }}
							/>
						</View>
						<Text className="text-xs text-ink px-2 py-0.5" numberOfLines={1}>
							{location.name}
						</Text>
					</Pressable>
				))}
			</ScrollView>
		</View>
	);
}

interface VolumeMenuProps {
	volume: Volume;
	/** Whether the disk belongs to this phone */
	isLocal: boolean;
	visible: boolean;
	onClose: () => void;
}

function VolumeMenu({ volume, isLocal, visible, onClose }: VolumeMenuProps) {
	const [classVisible, setClassVisible] = useState(false);
	const trackVolume = useLibraryAction("volumes.track");
	const untrackVolume = useLibraryAction("volumes.untrack");
	const indexVolume = useLibraryAction("volumes.index");
	const speedTestVolume = useLibraryAction("volumes.speed_test");
	const ejectVolume = useLibraryAction("volumes.eject");

	const isRemovable = volume.mount_type === "External";

	const handleTrack = async () => {
		try {
			await trackVolume.mutateAsync({
				fingerprint: volume.fingerprint,
				display_name: null,
			});
			onClose();
		} catch (error) {
			console.error("Failed to track volume:", error);
		}
	};

	const handleUntrack = async () => {
		try {
			await untrackVolume.mutateAsync({
				volume_id: volume.id,
			});
			onClose();
		} catch (error) {
			console.error("Failed to untrack volume:", error);
		}
	};

	const handleIndex = async () => {
		try {
			const result = await indexVolume.mutateAsync({
				fingerprint: volume.fingerprint,
				scope: "Recursive",
			});
			console.log("Volume indexed:", result.message);
			onClose();
		} catch (error) {
			console.error("Failed to index volume:", error);
		}
	};

	const handleSpeedTest = async () => {
		try {
			const result = await speedTestVolume.mutateAsync({
				fingerprint: volume.fingerprint,
			});
			console.log(
				"Speed test complete:",
				result.read_speed_mbps,
				"MB/s read,",
				result.write_speed_mbps,
				"MB/s write"
			);
			onClose();
		} catch (error) {
			console.error("Failed to run speed test:", error);
		}
	};

	const handleEject = async () => {
		try {
			const result = await ejectVolume.mutateAsync({
				fingerprint: volume.fingerprint,
			});
			if (result.success) {
				console.log("Volume ejected successfully");
			} else {
				console.error("Eject failed:", result.message);
			}
			onClose();
		} catch (error) {
			console.error("Failed to eject volume:", error);
		}
	};

	return (
		<Modal
			visible={visible}
			transparent
			animationType="fade"
			onRequestClose={onClose}
		>
			<View className="flex-1 justify-end">
				<Backdrop onPress={onClose} />
				<View className="bg-app-dark-box rounded-t-2xl">
					<View className="px-4 py-6 gap-2">
						<Text className="text-ink text-lg font-semibold mb-2">
							{volume.display_name || volume.name}
						</Text>

						{/* A provider does not say what holds its data. */}
						{!volume.cloud_identifier && (
							<>
								<Pressable
									accessibilityRole="button"
									accessibilityState={{ expanded: classVisible }}
									onPress={() => setClassVisible((visible) => !visible)}
									className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
								>
									<Text className="text-2xl">💽</Text>
									<Text className="text-ink text-base flex-1">Disk Type</Text>
									<Text className="text-ink-dull text-sm">{DISK_TYPE_LABELS[volumeClass(volume)]}</Text>
								</Pressable>
								{classVisible && <VolumeClass volume={volume} isLocal={isLocal} />}
							</>
						)}

						{!volume.is_tracked && (
							<Pressable
								accessibilityRole="button"
								onPress={handleTrack}
								disabled={trackVolume.isPending}
								className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
							>
								<Text className="text-2xl">👁️</Text>
								<Text className="text-ink text-base flex-1">
									Track Volume
								</Text>
								{trackVolume.isPending && (
									<Text className="text-ink-dull text-sm">Loading...</Text>
								)}
							</Pressable>
						)}

						{volume.is_tracked && (
							<Pressable
								accessibilityRole="button"
								onPress={handleUntrack}
								disabled={untrackVolume.isPending}
								className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
							>
								<Text className="text-2xl">🚫</Text>
								<Text className="text-status-error text-base flex-1">
									Untrack Volume
								</Text>
								{untrackVolume.isPending && (
									<Text className="text-ink-dull text-sm">Loading...</Text>
								)}
							</Pressable>
						)}

						<View className="border-t border-app-line my-1" />

						{volume.is_mounted && (
							<Pressable
								accessibilityRole="button"
								onPress={handleIndex}
								disabled={indexVolume.isPending}
								className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
							>
								<Text className="text-2xl">🗄️</Text>
								<Text className="text-ink text-base flex-1">
									Index Volume
								</Text>
								{indexVolume.isPending && (
									<Text className="text-ink-dull text-sm">Loading...</Text>
								)}
							</Pressable>
						)}

						{volume.is_mounted && (
							<Pressable
								accessibilityRole="button"
								onPress={handleSpeedTest}
								disabled={speedTestVolume.isPending}
								className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
							>
								<Text className="text-2xl">⚡</Text>
								<Text className="text-ink text-base flex-1">
									Speed Test
								</Text>
								{speedTestVolume.isPending && (
									<Text className="text-ink-dull text-sm">Testing...</Text>
								)}
							</Pressable>
						)}

						{isRemovable && volume.is_mounted && (
							<Pressable
								accessibilityRole="button"
								onPress={handleEject}
								disabled={ejectVolume.isPending}
								className="flex-row items-center gap-3 px-4 py-3 rounded-lg active:bg-app-box"
							>
								<Text className="text-2xl">⏏️</Text>
								<Text className="text-ink text-base flex-1">
									Eject
								</Text>
								{ejectVolume.isPending && (
									<Text className="text-ink-dull text-sm">Ejecting...</Text>
								)}
							</Pressable>
						)}

						<View className="border-t border-app-line my-1" />

						<Pressable
							accessibilityRole="button"
							onPress={onClose}
							className="px-4 py-3 rounded-lg bg-app-box active:bg-app-hover"
						>
							<Text className="text-ink text-base text-center">Cancel</Text>
						</Pressable>
					</View>
				</View>
			</View>
		</Modal>
	);
}

interface VolumeBarProps {
	volume: Volume;
	index: number;
	isLocal: boolean;
}

function VolumeBar({ volume, isLocal }: VolumeBarProps) {
	const { t } = useTranslation("common");
	const [indexingProgress, setIndexingProgress] = useState<IndexingProgress | null>(null);
	const [menuVisible, setMenuVisible] = useState(false);
	const client = useWingDriveClient();


	// Subscribe to job events for this volume
	useEffect(() => {
		if (!client) return;

		let unsubscribe: (() => void) | undefined;
		let isCancelled = false;

		const handleEvent = (event: Event) => {
			const currentJobId = useVolumeIndexingStore.getState().getJobId(volume.fingerprint);
			if (event === "Refresh" && currentJobId) {
				// The end of the job can be among the lost events, and the bar would stay forever.
				void readJobEnd(client, currentJobId).then((end) => {
					const isSameJob = useVolumeIndexingStore.getState().getJobId(volume.fingerprint) === currentJobId;
					if (end && isSameJob && !isCancelled) setIndexingProgress(null);
				});
			}
			const update = volumeIndexingUpdate(event, currentJobId);
			if (update !== undefined) setIndexingProgress(update);
		};

		const filter: { event_types: EventVariant[]; resource_type: undefined; path_scope: undefined; library_id: undefined } = {
			event_types: [
				'JobProgress',
				'JobCompleted',
				'JobFailed',
				'JobCancelled',
				'Refresh'
			],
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

	const usage = volumeUsage(volume);
	if (!usage) return null;
	const { totalCapacity, availableBytes, uniquePercent, duplicatePercent } = usage;

	// Convert enum values to strings for safe rendering
	const fileSystem = fileSystemLabel(volume.file_system);
	const diskType = volumeClass(volume);

	const iconSrc = getVolumeIcon(volume.volume_type, volume.name);
	// "Primary" and friends become words the user knows, translated by LocalizedText (MOB-017).
	const volumeTypeStr = volumeTypeLabel(volume.volume_type);

	return (
		<>
			<VolumeMenu
				volume={volume}
				isLocal={isLocal}
				visible={menuVisible}
				onClose={() => setMenuVisible(false)}
			/>

			<View className="bg-app-box border border-app-line/50 rounded-lg overflow-hidden">
				{/* Top row: Info */}
				<View className="flex-row items-center gap-3 px-3 py-2">
					<Image
						source={iconSrc}
						className="w-6 h-6 opacity-80"
						style={{ resizeMode: "contain" }}
					/>

					<View className="flex-1">
						<View className="flex-row items-center gap-2 mb-1">
							<Text className="text-ink text-sm font-semibold shrink">
								{volume.display_name || volume.name}
							</Text>
						</View>

						<View className="flex-row flex-wrap items-center gap-1.5">
							{fileSystem && (
								<View className="px-1.5 py-0.5 bg-app-box border border-app-line rounded-sm">
									<Text className="text-ink-dull text-[10px]">{fileSystem}</Text>
								</View>
							)}
							{diskType !== "Unknown" && (
								<View className="px-1.5 py-0.5 bg-app-box border border-app-line rounded-sm">
									<Text className="text-ink-dull text-[10px]">
										{`${t(DISK_TYPE_LABELS[diskType])} · ${t(classSource(volume))}`}
									</Text>
								</View>
							)}
							{volumeTypeStr && (
								<View className="px-1.5 py-0.5 bg-app-box border border-app-line rounded-sm">
									<Text className="text-ink-dull text-[10px]">{volumeTypeStr}</Text>
								</View>
							)}
							{indexingProgress ? (
								<View className="px-1.5 py-0.5 bg-accent/20 border border-accent/30 rounded-sm">
									<Text className="text-link text-[10px] font-medium">
										{indexingProgress.filesIndexed.toLocaleString()} files
										{indexingProgress.rate > 0 && (
											<Text className="text-link ml-1">
												{" "}({Math.round(indexingProgress.rate)}/s)
											</Text>
										)}
									</Text>
								</View>
							) : (
								volume.total_files != null && (
									<View className="px-1.5 py-0.5 bg-accent/10 border border-accent/20 rounded-sm">
										<Text className="text-link text-[10px]">
											{volume.total_files.toLocaleString()} files
										</Text>
									</View>
								)
							)}
						</View>
					</View>

					<View className="items-end">
						<Text className="text-ink text-sm font-medium">
							{formatBytes(totalCapacity)}
						</Text>
						<Text className="text-ink-dull text-[10px]">
							{t("{{size}} free", { size: formatBytes(availableBytes) })}
						</Text>
					</View>

					<Pressable
						accessibilityRole="button"
						accessibilityLabel={t("More actions for {{name}}", { name: t(volume.display_name || volume.name) })}
						hitSlop={8}
						onPress={() => setMenuVisible(true)}
						className="px-1.5 py-1 active:bg-app-hover rounded-sm self-start"
					>
						<Text className="text-ink-dull text-xl leading-none">⋮</Text>
					</Pressable>
				</View>

			{/* Bottom: Capacity bar */}
			<View className="px-3 pb-3 pt-2">
				<View className="bg-app border border-app-line h-8 rounded-md overflow-hidden relative">
					{/* Base capacity visualization */}
					<View className="flex-row h-full">
						<View
							className="bg-accent border-r border-accent-deep"
							style={{ width: `${uniquePercent}%` }}
						/>
						<View
							className="bg-accent/60"
							style={{ width: `${duplicatePercent}%` }}
						/>
					</View>

					{/* Indexing progress overlay */}
					{indexingProgress && (
						<View
							className="bg-accent-deep border-r-2 border-accent-deep absolute inset-y-0 left-0"
							style={{ width: `${(indexingProgress.bytesIndexed / totalCapacity) * 100}%` }}
						/>
					)}

					{/* Center label showing indexing status */}
					{indexingProgress && (
						<View className="absolute inset-0 flex items-center justify-center">
							<Text className="text-ink text-xs font-medium">
								Indexing: {(indexingProgress.percentage * 100).toFixed(1)}%
								<Text className="text-ink ml-2">
									{" "}{formatBytes(indexingProgress.bytesIndexed)} / {formatBytes(totalCapacity)}
								</Text>
							</Text>
						</View>
					)}
				</View>
			</View>
		</View>
		</>
	);
}
