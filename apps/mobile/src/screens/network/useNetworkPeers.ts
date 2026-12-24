import { useMemo } from "react";
import { useIsFocused } from "expo-router";
import { useCoreQuery, useNormalizedQuery } from "../../client";
import { useWingdropStore } from "../../stores/wingdrop";
import { mergePeers, peerHealth, phoneStatus, type DeviceAlert, type NetworkPeer, type StatusLabel } from "./peerStatus";

/**
 * `WingdropGate` reads the devices again when the core says that one changed. The timer only keeps
 * the latency fresh and covers a missing event stream.
 */
export const PEER_REFRESH_MS = 30_000;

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

	const peers = useMemo(
		() =>
			mergePeers(paired.data?.devices, devices.data, wingdrop.data).map((peer): PeerWithStatus => {
				// What this phone needs comes from `useThisPhone`.
				if (peer.isCurrent) return { ...peer, alerts: [], status: phoneStatus([]) };
				return { ...peer, ...peerHealth(peer, { sent, results, dismissed }) };
			}),
		[devices.data, dismissed, paired.data, results, sent, wingdrop.data],
	);

	return {
		peers,
		volumes: volumes.data?.volumes,
		/** Devices that act as paired with this phone, which has no record of them. Their names are not verified. */
		callers: paired.data?.unpairedCallers ?? [],
		/** The paired devices were read at least once */
		loaded: !!paired.data,
		error: paired.error,
		refetch: () => Promise.all([paired.refetch(), devices.refetch(), wingdrop.refetch()]),
	};
}
