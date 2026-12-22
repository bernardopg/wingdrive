import { useIsFocused } from "expo-router";
import { WingMobileCore } from "wing-mobile-core";
import { useCoreQuery } from "../../client";
import { useStorageAccess } from "../../components/StorageAccessCard";
import { backgroundSyncHints } from "../../hooks/backgroundSync";
import { useBackgroundSync } from "../../hooks/useBackgroundSync";
import { networkStatus, phoneAlerts } from "./peerStatus";
import { PEER_REFRESH_MS, type useNetworkPeers } from "./useNetworkPeers";

/** State of this phone: its networking, and what keeps it from syncing or receiving files. */
export function useThisPhone({ peers, volumes }: Pick<ReturnType<typeof useNetworkPeers>, "peers" | "volumes">) {
	const network = useCoreQuery("network.status", null, {
		refetchInterval: useIsFocused() ? PEER_REFRESH_MS : false,
	});
	const config = useCoreQuery("config.app.get", null);
	const storageAccess = useStorageAccess();
	const background = useBackgroundSync();
	const peer = peers.find((item) => item.isCurrent);
	const stopped = backgroundSyncHints(background.state).includes("stopped");

	return {
		peer,
		network: network.data,
		config: config.data,
		status: networkStatus({
			status: network.data,
			failed: !!network.error,
			enabled: config.data?.services.networking_enabled,
		}),
		alerts: phoneAlerts({
			deviceId: peer?.id,
			volumes,
			backgroundError: stopped ? (background.state.lastError ?? "") : undefined,
			storageAccess,
		}),
		openStorageSettings: () => WingMobileCore.openAllFilesAccessSettings(),
		restartBackgroundSync: () => background.setEnabled(true),
		refetch: () => Promise.all([network.refetch(), config.refetch()]),
	};
}
