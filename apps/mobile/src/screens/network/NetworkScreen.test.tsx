import { act } from "react";
import { afterEach, describe, expect, test } from "bun:test";
import type { PairedDeviceInfo } from "@wingdrive/ts-client";
import { alert, router, screen } from "../../__fixtures__/screenTest";
import { registerScreenTest, mutate, mutateAsync, queries, query, refetch } from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";
import { pickNext } from "../../__fixtures__/fileSystem";
import { sentTo } from "../../__fixtures__/wingdrop";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();
afterEach(() => useWingdropStore.getState().reset());

const { NetworkScreen } = await import("./NetworkScreen");
const peer: PairedDeviceInfo = {
	id: "peer", name: "Office computer", deviceType: "Desktop", osVersion: "Linux", appVersion: "3.9.0",
	isConnected: true, lastSeen: "2026-11-29T00:00:00Z",
};
const travel = { ...peer, id: "offline", name: "Travel computer", isConnected: false };

function showPeers(...devices: PairedDeviceInfo[]) {
	queries.set("network.devices.list", { data: { devices, connected: devices.filter((d) => d.isConnected).length, total: devices.length } });
	return screen.render(<NetworkScreen />);
}

const spinning = () => screen.button("Refresh").getAttribute("aria-busy");

describe("Network screen", () => {
	test("shows the state of the phone and of each device in words, not only in color", async () => {
		queries.set("network.status", { data: { running: true, node_id: "phone-node" } });
		await showPeers(travel, peer);
		expect(query).toHaveBeenCalledWith("network.devices.list", { connectedOnly: false }, { refetchInterval: 30_000 });
		for (const value of ["phone-node", "1/2", peer.name, travel.name]) expect(screen.text()).toContain(value);
		expect(screen.statuses()).toEqual([
			{ severity: "ok", label: "P2P enabled" },
			{ severity: "ok", label: "Connected" },
			{ severity: "offline", label: "Disconnected" },
		]);
	});

	test("timed reads never show the refresh spinner; a pull shows it until the reads end", async () => {
		queries.set("network.status", { data: { running: true }, isRefetching: true });
		await showPeers(peer);
		expect(spinning()).toBe("false");
		let finish: () => void = () => {};
		refetch.mockImplementationOnce(() => new Promise<void>((resolve) => { finish = resolve; }));
		await screen.press("Refresh");
		expect(refetch).toHaveBeenCalled();
		expect(spinning()).toBe("true");
		await act(async () => finish());
		expect(spinning()).toBe("false");
	});

	test("a failed read keeps the devices already shown and is not an empty list", async () => {
		await showPeers();
		expect(screen.text()).toContain("No paired devices yet");
		queries.set("network.devices.list", { error: new Error("Network unavailable") });
		await screen.render(<NetworkScreen />);
		expect(screen.text()).toContain("Network unavailable");
		expect(screen.text()).not.toContain("No paired devices yet");
		queries.set("network.devices.list", {
			data: { devices: [peer], connected: 1, total: 1 }, error: new Error("Network unavailable"),
		});
		await screen.render(<NetworkScreen />);
		expect(screen.text()).toContain(peer.name);
		expect(screen.text()).toContain("This is the last known state.");
	});

	test("opens the Wingdrop history", async () => {
		await screen.render(<NetworkScreen />);
		await screen.press("Wingdrop history");
		expect(router.push).toHaveBeenLastCalledWith("/wingdrop-history");
	});

	test("claims nothing about the network before it is read", async () => {
		await screen.render(<NetworkScreen />);
		expect(screen.statuses()).toEqual([]);
		expect(screen.text()).not.toContain("No paired devices yet");
	});

	test("marks a device whose last send failed", async () => {
		useWingdropStore.setState({
			sent: { j: sentTo("Office computer", { deviceId: "peer" }) },
			results: { j: { status: "failed", error: "Connection lost" } },
		});
		await showPeers({ ...peer, health: { severity: "warning", reasons: ["last_drop_failed"] } });
		expect(screen.statuses()).toContainEqual({ severity: "warning", label: "The last send failed" });
	});

	test("explains what the phone needs, with the way to solve it", async () => {
		nativeModule.hasAllFilesAccess.mockReturnValue(false);
		await showPeers();
		await screen.press("Open settings: WingDrive cannot read the files on this device");
		expect(nativeModule.openAllFilesAccessSettings).toHaveBeenCalledTimes(1);
	});

	test("a tap opens the device and the send button is only on connected ones", async () => {
		await showPeers(peer, travel);
		await screen.press(`${travel.name}, Disconnected`);
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/device", params: { id: travel.id } });
		expect(() => screen.button(`Send files to ${travel.name}`)).toThrow();

		pickNext("a.txt");
		mutateAsync.mockResolvedValueOnce({ id: "job" });
		await screen.press(`Send files to ${peer.name}`);
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.send", expect.objectContaining({ device_id: peer.id }));
	});

	test("quick actions open from the button or a long press, without sending to a device that is away", async () => {
		await showPeers(peer, travel);
		await screen.press(`More actions for ${peer.name}`);
		expect(screen.text()).toContain("Send files");
		await screen.press("Browse files");
		expect(router.push).toHaveBeenLastCalledWith({
			pathname: "/explorer", params: { type: "view", view: "device", id: peer.id },
		});
		await screen.longPress(`${travel.name}, Disconnected`);
		expect(screen.text()).not.toContain("Send files");
		await screen.press("Device details");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/device", params: { id: travel.id } });
	});

	test("submits unpair only after confirmation and reports failures", async () => {
		await showPeers(peer);
		await screen.press(`More actions for ${peer.name}`);
		await screen.press("Unpair");
		expect(alert.mock.lastCall?.slice(0, 2)).toEqual([`Unpair ${peer.name}?`, "Remove the pairing with this device?"]);
		expect(mutateAsync).not.toHaveBeenCalled();
		mutateAsync.mockRejectedValueOnce(new Error("Could not contact the core"));
		await screen.confirmAlert("Unpair");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.device.revoke", {
			device_id: peer.id, remove_from_library: false,
		});
		expect(alert).toHaveBeenLastCalledWith("Error", "Could not contact the core");
	});

	test("opens join or generate and refreshes peer status when pairing closes", async () => {
		await showPeers();
		await screen.press("Join with Code");
		expect(screen.text()).toContain("Enter pairing code");
		await screen.press("✕");
		expect(screen.text()).not.toContain("Enter pairing code");
		expect(refetch).toHaveBeenCalled();
		await screen.press("Generate Code");
		await screen.press("Generate Pairing Code");
		expect(mutate).toHaveBeenLastCalledWith("network.pair.generate", {}, undefined);
	});
});
