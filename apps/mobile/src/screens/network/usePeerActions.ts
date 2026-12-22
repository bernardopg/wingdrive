import { useCallback } from "react";
import { Alert } from "react-native";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { useCoreAction } from "../../client";
import type { NetworkPeer } from "./peerStatus";

type Peer = Pick<NetworkPeer, "id" | "name">;

export function deviceHref(id: string) {
	return { pathname: "/device" as const, params: { id } };
}

/** What can be done with a device, from its row, its quick actions and its profile. */
export function usePeerActions({ onUnpaired }: { onUnpaired?: () => void } = {}) {
	const { t } = useTranslation("common");
	const router = useRouter();
	const queryClient = useQueryClient();
	const { mutateAsync: revoke } = useCoreAction("network.device.revoke");

	const openProfile = useCallback((peer: Pick<Peer, "id">) => router.push(deviceHref(peer.id)), [router]);

	const browse = useCallback(
		(peer: Pick<Peer, "id">) =>
			router.push({ pathname: "/explorer", params: { type: "view", view: "device", id: peer.id } }),
		[router],
	);

	const unpair = useCallback(
		(peer: Peer) => {
			const run = async () => {
				try {
					await revoke({ device_id: peer.id, remove_from_library: false });
					onUnpaired?.();
				} catch (error) {
					Alert.alert(t("Error"), error instanceof Error ? error.message : String(error));
				} finally {
					for (const key of ["network.devices.list", "network.wingdrop.peers"]) {
						void queryClient.invalidateQueries({ queryKey: ["core", key] });
					}
					void queryClient.invalidateQueries({ queryKey: ["query:devices.list"] });
				}
			};
			Alert.alert(t("Unpair {{name}}?", { name: peer.name }), t("Remove the pairing with this device?"), [
				{ text: t("Cancel"), style: "cancel" },
				{ text: t("Unpair"), style: "destructive", onPress: () => void run() },
			]);
		},
		[onUnpaired, queryClient, revoke, t],
	);

	return { openProfile, browse, unpair };
}
