import { describe, expect, test } from "bun:test";
import type { PairedDeviceInfo } from "@wingdrive/ts-client";
import { alert, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, mutate, queries, query, refetch, settleAction } from "../../__fixtures__/screenClient";

registerScreenTest();

const { NetworkScreen } = await import("./NetworkScreen");
const peer: PairedDeviceInfo = {
	id: "peer", name: "Office computer", deviceType: "Desktop", osVersion: "Linux", appVersion: "3.9.0",
	isConnected: true, lastSeen: "2026-11-29T00:00:00Z",
};

function showPeers(...devices: PairedDeviceInfo[]) {
	queries.set("network.devices.list", { data: { devices, connected: devices.filter((d) => d.isConnected).length, total: devices.length } });
	return screen.render(<NetworkScreen />);
}

describe("Network screen", () => {
	test("shows peer status and refreshes both network queries on request", async () => {
		queries.set("network.status", { data: { running: true, node_id: "phone-node" } });
		await showPeers(peer, { ...peer, id: "offline", name: "Travel computer", isConnected: false });
		expect(query).toHaveBeenCalledWith("network.devices.list", { connectedOnly: false }, { refetchInterval: 5000 });
		for (const value of ["P2P enabled", "phone-node", "1/2", peer.name, "Connected", "Travel computer", "Offline"]) {
			expect(screen.text()).toContain(value);
		}
		await screen.press("Refresh");
		expect(refetch).toHaveBeenCalledTimes(2);
	});

	test("distinguishes a failed paired-device query from an empty peer list", async () => {
		await showPeers();
		expect(screen.text()).toContain("No paired devices yet");
		queries.set("network.devices.list", { error: new Error("Network unavailable") });
		await screen.render(<NetworkScreen />);
		expect(screen.text()).toContain("Network unavailable");
		expect(screen.text()).not.toContain("No paired devices yet");
	});

	test("submits unpair only after confirmation, reports failures and refreshes peers", async () => {
		await showPeers(peer);
		await screen.longPress(peer.name);
		expect(alert.mock.lastCall?.slice(0, 2)).toEqual(["Unpair device", "Remove the pairing with this device?"]);
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Unpair");
		expect(mutate).toHaveBeenLastCalledWith("network.device.revoke", {
			device_id: peer.id, remove_from_library: false,
		}, expect.any(Object));
		await settleAction("network.device.revoke", undefined, new Error("Could not contact the core"));
		expect(alert).toHaveBeenLastCalledWith("Error", "Could not contact the core");
		expect(refetch).toHaveBeenCalledTimes(1);
	});

	test("opens join or generate and refreshes peer status when pairing closes", async () => {
		await showPeers();
		await screen.press("Join with Code");
		expect(screen.text()).toContain("Enter pairing code");
		await screen.press("✕");
		expect(screen.text()).not.toContain("Enter pairing code");
		expect(refetch).toHaveBeenCalledTimes(1);
		await screen.press("Generate Code");
		await screen.press("Generate Pairing Code");
		expect(mutate).toHaveBeenLastCalledWith("network.pair.generate", {}, undefined);
	});
});
