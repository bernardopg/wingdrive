import { describe, expect, test } from "bun:test";
import type { Device, PairedDeviceInfo, Volume } from "@wingdrive/ts-client";
import { sentTo } from "../../__fixtures__/wingdrop";
import { REASON_SEVERITY, type DeviceHealth } from "@wingdrive/ts-client";
import cases from "../../../../../packages/ts-client/src/__fixtures__/deviceHealth.json";
import { mergePeers, mustPairAgain, networkStatus, peerHealth, phoneAlerts, phoneStatus } from "./peerStatus";

const paired = (id: string, name: string, isConnected = false): PairedDeviceInfo =>
	({ id, name, isConnected, deviceType: "Desktop", osVersion: "Linux", appVersion: "3.17.0", lastSeen: "", knownThere: null });
const device = (id: string, fields: Partial<Device> = {}) => ({ id, name: id, ...fields }) as Device;
const disk = (fields: Partial<Volume> = {}) => ({
	id: "disk", device_id: "desk", is_user_visible: true, volume_type: "Primary",
	total_capacity: 1000, available_space: 40, ...fields,
}) as Volume;
const none = { sent: {}, results: {}, dismissed: [] };

describe("device list", () => {
	test("keeps one row per device, in name order whatever order the core answers", () => {
		const lists = [[paired("b", "Beta"), paired("a", "Alpha")], [device("phone", { name: "Phone", is_current: true }), device("a")]] as const;
		const names = mergePeers(...lists).map((peer) => peer.name);
		expect(names).toEqual(["Alpha", "Beta", "Phone"]);
		expect(mergePeers([...lists[0]].reverse(), [...lists[1]].reverse()).map((peer) => peer.name)).toEqual(names);
	});

	test("whether a paired device is connected has one source", () => {
		expect(mergePeers([paired("a", "A", false)], [device("a", { is_connected: true })])[0].isConnected).toBe(false);
		expect(mergePeers([paired("a", "A", true)], [device("a", { is_connected: false })])[0].isConnected).toBe(true);
		expect(mergePeers([], [device("a", { is_connected: true })])[0].isConnected).toBe(true);
	});

	test("a library device that was never paired is not a peer to send to", () => {
		expect(mergePeers([], [device("a")])[0].isPaired).toBe(false);
		expect(mergePeers([], [device("a", { is_paired: true })])[0].isPaired).toBe(true);
	});
});

describe("state of a device", () => {
	const peer = (health: DeviceHealth, isConnected = true) =>
		({ id: "desk", isConnected, paired: { ...paired("desk", "Desk", isConnected), health } });
	const lost: DeviceHealth = { severity: "warning", reasons: ["last_drop_failed"] };
	const failed = { ...none, sent: { j: sentTo("Desk") }, results: { j: { status: "failed" as const, error: "Connection lost" } } };

	// The core, `wing` and the desktop are tested with the same cases.
	for (const { name, isConnected, health } of cases as { name: string; isConnected: boolean; health: DeviceHealth }[]) {
		test(`shows what the core decided: ${name}`, () => {
			const { status, alerts } = peerHealth(peer(health, isConnected), none);
			expect(status.severity).toBe(health.severity);
			expect(alerts.map(({ id }) => id)).toEqual(health.reasons.filter((reason) => reason !== "unreachable"));
			if (health.reasons.length > 0) expect(REASON_SEVERITY[health.reasons[0]]).toBe(health.severity);
		});
	}

	test("a failed send shows its error until the person dismisses it", () => {
		expect(peerHealth(peer(lost), failed)).toMatchObject({
			status: { severity: "warning", key: "The last send failed" },
			alerts: [{ jobId: "j", detail: "Connection lost" }],
		});
		expect(peerHealth(peer(lost), { ...failed, dismissed: ["j"] })).toEqual({
			status: { severity: "ok", key: "Connected" }, alerts: [],
		});
		const both: DeviceHealth = { severity: "error", reasons: ["not_paired_there", "last_drop_failed"] };
		expect(peerHealth(peer(both), { ...failed, dismissed: ["j"] }).status.severity).toBe("error");
	});

	test("the phone reports no failure that the core does not", () => {
		expect(peerHealth(peer({ severity: "ok", reasons: [] }), failed).alerts).toEqual([]);
	});

	test("a pairing that one side lost has to be made again", () => {
		expect(mustPairAgain(peer({ severity: "error", reasons: ["not_paired_there"] }))).toBe(true);
		expect(mustPairAgain(peer({ severity: "error", reasons: ["identity_mismatch"] }))).toBe(true);
		expect(mustPairAgain(peer(lost))).toBe(false);
		expect(mustPairAgain({})).toBe(false);
	});

	test("a device that was never paired is connected or not", () => {
		expect(peerHealth({ id: "a", isConnected: true }, none).status.severity).toBe("ok");
		expect(peerHealth({ id: "a", isConnected: false }, none).status.severity).toBe("offline");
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
		expect(phoneStatus([])).toEqual({ severity: "ok", key: "This device" });
		expect(phoneStatus(phoneAlerts({ storageAccess: false })).severity).toBe("warning");
	});

	test("only its visible main disk counts as low", () => {
		const alerts = (fields: Partial<Volume>) => phoneAlerts({ deviceId: "desk", volumes: [disk(fields)], storageAccess: true });
		expect(alerts({})).toMatchObject([{ severity: "warning", values: { space: "40.0 B" } }]);
		expect(alerts({ available_space: 50 })).toEqual([]);
		expect(alerts({ volume_type: "External" })).toEqual([]);
		expect(alerts({ is_user_visible: false })).toEqual([]);
		expect(alerts({ device_id: "nas" })).toEqual([]);
		expect(alerts({ total_capacity: 0, available_space: 0 })).toEqual([]);
	});
});
