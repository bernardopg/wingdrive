import { useMemo } from "react";
import { useIsFocused } from "expo-router";
import { useCoreQuery, useNormalizedQuery } from "../../client";
import { useWingdropStore } from "../../stores/wingdrop";
import { mergePeers, peerAlerts, peerStatus, type DeviceAlert, type NetworkPeer, type StatusLabel } from "./peerStatus";

/** Connections change without an event, so the lists are also read on a timer. */
export const PEER_REFRESH_MS = 5000;

export interface PeerWithStatus extends NetworkPeer {
	alerts: DeviceAlert[];
	status: StatusLabel;
}

/** Every device with its state. A failed read keeps the devices already shown. */
export function useNetworkPeers() {
	// Screens under another one stay mounted; only the one on top needs to keep reading.
	const refetchInterval = useIsFocused() ? PEER_REFRESH_MS : false;
	const paired = useCoreQuery("network.devices.list", { connectedOnly: false }, { refetchInterval });
	const devices = useNormalizedQuery({
		query: "devices.list",
		input: { include_offline: true, include_details: false, show_paired: true },
		resourceType: "device",
		refetchInterval,
	});
	const wingdrop = useCoreQuery("network.wingdrop.peers", null, { refetchInterval });
	const volumes = useNormalizedQuery({ query: "volumes.list", input: { filter: "All" }, resourceType: "volume" });
	const sent = useWingdropStore((state) => state.sent);
	const results = useWingdropStore((state) => state.results);
	const dismissed = useWingdropStore((state) => state.dismissed);

	const volumeList = volumes.data?.volumes;
	const peers = useMemo(
		() =>
			mergePeers(paired.data?.devices, devices.data, wingdrop.data).map((peer): PeerWithStatus => {
				const alerts = peerAlerts(peer, { volumes: volumeList, sent, results, dismissed });
				return { ...peer, alerts, status: peerStatus(peer, alerts) };
			}),
		[devices.data, dismissed, paired.data, results, sent, volumeList, wingdrop.data],
	);

	return {
		peers,
		volumes: volumeList,
		/** Devices that act as paired with this phone, which has no record of them. Their names are not verified. */
		callers: paired.data?.unpairedCallers ?? [],
		/** The paired devices were read at least once */
		loaded: !!paired.data,
		error: paired.error,
		refetch: () => Promise.all([paired.refetch(), devices.refetch(), wingdrop.refetch()]),
	};
}
