import { describe, expect, test } from "bun:test";
import type { Device, PairedDeviceInfo, Volume } from "@wingdrive/ts-client";
import { sentTo } from "../../__fixtures__/wingdrop";
import { mergePeers, networkStatus, peerAlerts, peerStatus, phoneAlerts } from "./peerStatus";

const paired = (id: string, name: string, isConnected = false): PairedDeviceInfo =>
	({ id, name, isConnected, deviceType: "Desktop", osVersion: "Linux", appVersion: "3.17.0", lastSeen: "", knownThere: null });
const device = (id: string, fields: Partial<Device> = {}) => ({ id, name: id, ...fields }) as Device;
const disk = (fields: Partial<Volume> = {}) => ({
	id: "disk", device_id: "desk", is_user_visible: true, volume_type: "Primary",
	total_capacity: 1000, available_space: 40, ...fields,
}) as Volume;
const none = { sent: {}, results: {}, dismissed: [] };
const online = { isCurrent: false, isConnected: true };
const away = { isCurrent: false, isConnected: false };

describe("device list", () => {
	test("keeps one row per device, in name order whatever order the core answers", () => {
		const lists = [[paired("b", "Beta"), paired("a", "Alpha")], [device("phone", { name: "Phone", is_current: true }), device("a")]] as const;
		const names = mergePeers(...lists).map((peer) => peer.name);
		expect(names).toEqual(["Alpha", "Beta", "Phone"]);
		expect(mergePeers([...lists[0]].reverse(), [...lists[1]].reverse()).map((peer) => peer.name)).toEqual(names);
	});

	test("one source that reads empty for a moment does not disconnect a device", () => {
		expect(mergePeers([paired("a", "A", false)], [device("a", { is_connected: true })])[0].isConnected).toBe(true);
		expect(mergePeers([paired("a", "A", true)], [device("a", { is_connected: false })])[0].isConnected).toBe(true);
		expect(mergePeers([paired("a", "A", false)], [device("a", { is_connected: false })])[0].isConnected).toBe(false);
	});

	test("a library device that was never paired is not a peer to send to", () => {
		expect(mergePeers([], [device("a")])[0].isPaired).toBe(false);
		expect(mergePeers([], [device("a", { is_paired: true })])[0].isPaired).toBe(true);
	});
});

describe("severity", () => {
	const failed = (error: string) => ({
		...none, sent: { j: sentTo("Desk") }, results: { j: { status: "failed" as const, error } },
	});

	test("green when connected, grey when away, yellow for low space, red for a failed send", () => {
		expect(peerStatus(online, []).severity).toBe("ok");
		expect(peerStatus(away, []).severity).toBe("offline");
		const low = peerAlerts({ id: "desk" }, { ...none, volumes: [disk()] });
		expect(peerStatus(online, low)).toMatchObject({ severity: "warning", values: { space: "40.0 B" } });
		// Being away explains more than its disk; a failed send still needs an answer.
		expect(peerStatus(away, low).severity).toBe("offline");
		const error = peerAlerts({ id: "desk" }, failed("Connection lost"));
		expect(error[0].detail).toBe("Connection lost");
		expect(peerStatus(online, error).severity).toBe("error");
		expect(peerStatus(away, error).severity).toBe("error");
	});

	test("a pairing the other device lost is an error, connected or not", () => {
		const forgotten = { id: "desk", paired: { ...paired("desk", "Desk", true), knownThere: false } };
		const alerts = peerAlerts(forgotten, failed("Unknown device"));
		expect(alerts[0].id).toBe("pairing");
		expect(peerStatus(online, alerts)).toMatchObject({ severity: "error", key: alerts[0].key });
		expect(peerStatus(away, alerts).severity).toBe("error");
		const known = { id: "desk", paired: { ...paired("desk", "Desk", true), knownThere: true } };
		expect(peerAlerts(known, none)).toEqual([]);
	});

	test("only the visible main disk of that device counts as low", () => {
		const alerts = (fields: Partial<Volume>) => peerAlerts({ id: "desk" }, { ...none, volumes: [disk(fields)] });
		expect(alerts({ available_space: 50 })).toEqual([]);
		expect(alerts({ volume_type: "External" })).toEqual([]);
		expect(alerts({ is_user_visible: false })).toEqual([]);
		expect(alerts({ device_id: "nas" })).toEqual([]);
		expect(alerts({ total_capacity: 0, available_space: 0 })).toEqual([]);
	});

	test("the other person's answer is not a fault, and silence is only a warning", () => {
		expect(peerAlerts({ id: "desk" }, failed("Desk declined the files"))).toEqual([]);
		expect(peerAlerts({ id: "desk" }, failed("Desk did not answer in time"))).toMatchObject([{ severity: "warning" }]);
	});

	test("a failure leaves when dismissed or after a later send works", () => {
		const state = failed("Connection lost");
		expect(peerAlerts({ id: "nas" }, state)).toEqual([]);
		expect(peerAlerts({ id: "desk" }, { ...state, dismissed: ["j"] })).toEqual([]);
		expect(peerAlerts({ id: "desk" }, {
			...state,
			sent: { ...state.sent, k: sentTo("Desk", { startedAt: 2 }) },
			results: { ...state.results, k: { status: "completed" } },
		})).toEqual([]);
	});
});

describe("this phone", () => {
	test("tells networking turned off from networking that failed", () => {
		const state = (running: boolean | undefined, enabled: boolean | undefined, failed = false) =>
			networkStatus({ status: running === undefined ? undefined : { running }, enabled, failed })?.severity;
		expect(state(true, true)).toBe("ok");
		expect(state(false, false)).toBe("offline");
		expect(state(false, true)).toBe("error");
		expect(state(undefined, true, true)).toBe("error");
		// Nothing is known yet: no color rather than a wrong one.
		expect(state(undefined, undefined)).toBeUndefined();
		expect(state(false, undefined)).toBeUndefined();
	});

	test("warns about what stops it from syncing or receiving", () => {
		expect(phoneAlerts({ storageAccess: true })).toEqual([]);
		expect(phoneAlerts({ deviceId: "desk", volumes: [disk()], storageAccess: false, backgroundError: "Refused" }).map(({ id }) => id))
			.toEqual(["background", "storage-access", "space:disk"]);
	});
});
