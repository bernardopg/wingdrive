import { useMemo } from "react";
import { useNormalizedQuery } from "../../../client";
import type { File } from "@wingdrive/ts-client";
import type { ExplorerParams } from "../explorerRoute";
import { virtualListing } from "./virtualListing";

export type VirtualViewType = "device" | "devices" | null;

export interface VirtualListingResult {
	files: File[] | null;
	isVirtualView: boolean;
	viewType: VirtualViewType;
	isLoading: boolean;
	error: Error | null;
	refetch: () => void;
}

/**
 * Virtual Listing Hook (Mobile)
 *
 * Detects virtual view types from navigation params and provides mapped File[] data.
 * Supports:
 * - { type: "view", view: "device", id: "device-123" }  → Locations + Volumes for that device
 * - { type: "view", view: "devices" }                   → All devices in library
 */
export function useVirtualListing(
	params: ExplorerParams | undefined,
): VirtualListingResult {
	const isVirtualView = params?.type === "view";
	const view = isVirtualView ? params.view : null;

	// Fetch devices
	const devicesQuery = useNormalizedQuery({
		query: "devices.list",
		input: {
			include_offline: true,
			include_details: false,
			show_paired: true,
		},
		resourceType: "device",
		enabled: isVirtualView,
	});

	// Fetch locations
	const locationsQuery =
		useNormalizedQuery({
			query: "locations.list",
			input: null,
			resourceType: "location",
			enabled: isVirtualView && view === "device",
		});

	// Fetch volumes
	const volumesQuery = useNormalizedQuery({
		query: "volumes.list",
		input: { filter: "All" },
		resourceType: "volume",
		enabled: isVirtualView && view === "device",
	});

	const devices = devicesQuery.data;
	const locations = locationsQuery.data?.locations;
	const volumes = volumesQuery.data?.volumes;
	const activeQueries = view === "device" ? [devicesQuery, locationsQuery, volumesQuery] : [devicesQuery];
	const files = useMemo(
		() => virtualListing(params, devices, locations, volumes),
		[params, devices, locations, volumes],
	);

	return {
		files,
		isVirtualView,
		viewType: view as VirtualViewType,
		isLoading: activeQueries.some((query) => query.isLoading),
		error: activeQueries.find((query) => query.error)?.error ?? null,
		refetch: () => {
			for (const query of activeQueries) void query.refetch();
		},
	};
}
