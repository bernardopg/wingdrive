import {
	getDeviceIcon,
	getVolumeIcon,
	mapDeviceToFile,
	mapLocationToFile,
	mapVolumeToFile,
	type Device,
	type File,
	type Location,
	type Volume,
} from "@wingdrive/ts-client";
import FolderIcon from "@wingdrive/assets/icons/Folder.webp";
import type { ExplorerParams } from "../explorerRoute";

type ListingDevice = Pick<Device, "id" | "name" | "slug" | "hardware_model" | "os">;
type ListingLocation = Pick<Location, "id" | "name" | "wing_path">;
type ListingVolume = Pick<Volume, "device_id" | "fingerprint" | "mount_point" | "name" | "display_name" | "total_capacity" | "volume_type">;

export function virtualListing(
	params: ExplorerParams | undefined,
	devices: readonly ListingDevice[] | undefined,
	locations: readonly ListingLocation[] | undefined,
	volumes: readonly ListingVolume[] | undefined,
): File[] | null {
	if (params?.type !== "view") return null;

	if (params.view === "devices") {
		return devices?.map((device) => mapDeviceToFile(device, getDeviceIcon(device))) ?? [];
	}

	if (params.view === "device" && params.id) {
		const device = devices?.find(({ id }) => id === params.id);
		if (!device) return [];

		const deviceLocations = locations?.filter(({ wing_path }) =>
			"Physical" in wing_path && wing_path.Physical.device_slug === device.slug,
		) ?? [];
		const deviceVolumes = volumes?.filter(({ device_id }) => device_id === device.id) ?? [];
		return [
			...deviceLocations.map((location) => mapLocationToFile(location, FolderIcon)),
			...deviceVolumes.map((volume) => mapVolumeToFile(volume, device.slug, getVolumeIcon(volume))),
		];
	}

	return [];
}
