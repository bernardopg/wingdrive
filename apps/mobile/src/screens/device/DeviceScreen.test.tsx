import { act } from "react";
import { afterEach, beforeEach, describe, expect, test } from "bun:test";
import type { DeviceHealth, WingdropPeer } from "@wingdrive/ts-client";
import { alert, router, screen, setRouteParams } from "../../__fixtures__/screenTest";
import { mutateAsync, queries, registerScreenTest } from "../../__fixtures__/screenClient";
import { device, library } from "../../__fixtures__/access";
import { drop, sentTo } from "../../__fixtures__/wingdrop";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();

const { DeviceScreen } = await import("./DeviceScreen");

const SWITCH = "Accept files automatically";
const paired = {
	id: "desk", name: "Desk", deviceType: "Desktop", osVersion: "Arch Linux", appVersion: "3.17.0",
	isConnected: true, lastSeen: "2026-12-22T10:00:00Z",
};
const desk = {
	id: "desk", name: "Desk", form_factor: "Desktop", os: "Linux", cpu_model: "Test CPU", is_connected: true, is_paired: true,
	memory_total_bytes: 2 ** 34,
};
const phone = { id: "phone", name: "My phone", form_factor: "Mobile", os: "Android", is_current: true };

function trust(fields: Partial<WingdropPeer> = {}) {
	const peer: WingdropPeer = {
		device_id: "desk", device_name: "Desk", is_connected: true, auto_accept: false, auto_accept_since: null, ...fields,
	};
	queries.set("network.wingdrop.peers", { data: [peer] });
}

function config(wingdrop: { enabled: boolean }) {
	queries.set("config.app.get", { data: { services: { networking_enabled: true }, wingdrop: { ...wingdrop, effective_destination: "/private/Downloads" } } });
}

function connected(isConnected: boolean, health?: DeviceHealth) {
	const route = isConnected ? { connectionMethod: "LocalNetwork", latencyMs: 12 } : {};
	queries.set("network.devices.list", { data: { devices: [{ ...paired, isConnected, health, ...route }], total: 1, connected: 1 } });
	queries.set("devices.list", { data: [phone, { ...desk, is_connected: isConnected }] });
	trust({ is_connected: isConnected });
}

beforeEach(() => {
	setRouteParams({ id: "desk" });
	queries.set("network.status", { data: { running: true } });
	config({ enabled: true });
	connected(true);
});
afterEach(() => useWingdropStore.getState().reset());

const show = () => screen.render(<DeviceScreen />);

describe("Device details", () => {
	test("shows the state and what is known about the device", async () => {
		await show();
		expect(screen.statuses()).toEqual([{ severity: "ok", label: "Connected" }]);
		for (const text of ["Desk", "Arch Linux", "Test CPU", "16.0 GB", "Local network · 12 ms", "3.17.0"]) {
			expect(screen.text()).toContain(text);
		}
	});

	test("sends nothing to a device that is away and says why", async () => {
		connected(false);
		await show();
		expect(screen.statuses()).toEqual([{ severity: "offline", label: "Disconnected" }]);
		expect(screen.text()).toContain("Files can be sent when the device is connected.");
		expect(screen.text()).toContain("Last seen:");
		expect(screen.text()).not.toContain("Local network");
		expect(screen.button("Send files to Desk").getAttribute("aria-disabled")).toBe("true");
	});

	test("explains a failed send until it is dismissed, and lists only this device's transfers", async () => {
		connected(true, { severity: "warning", reasons: ["last_drop_failed"] });
		useWingdropStore.setState({
			sent: { j: sentTo("Desk") },
			results: { j: { status: "failed", error: "Connection lost" } },
		});
		queries.set("network.wingdrop.incoming", {
			data: [drop("other", "receiving", { offer: { from_device_id: "nas", from_device_name: "Shelf" } })],
		});
		await show();
		expect(screen.statuses()[0]).toEqual({ severity: "warning", label: "The last send failed" });
		expect(screen.text()).toContain("Connection lost");
		expect(screen.text()).not.toContain("Shelf");
		await screen.press("Dismiss: The last send failed");
		expect(screen.statuses()[0]).toEqual({ severity: "ok", label: "Connected" });
	});

	test("lists everything that needs attention and offers to pair again", async () => {
		connected(true, { severity: "error", reasons: ["not_paired_there", "low_space"] });
		await show();
		expect(screen.statuses()).toEqual([
			{ severity: "error", label: "That device has no record of this pairing" },
			{ severity: "error", label: "That device has no record of this pairing" },
			{ severity: "warning", label: "Little space left for files on that device" },
		]);
		expect(screen.button("Send files to Desk").getAttribute("aria-disabled")).toBe("true");
		await screen.press("Pair again: That device has no record of this pairing");
		expect(screen.text()).toContain("Generate Pairing Code");
	});

	test("shows what the device may see, where each role comes from, and leads to the choice", async () => {
		const libraries = [
			library("Photos", { role: "editor", given: "editor", manager_name: "My phone" }),
			library("Papers"),
			library("Home", { role: "viewer", every_paired_device: "viewer", can_change: false, manager_name: "NAS" }),
		];
		queries.set("access.devices", { data: [device("Desk", { choice: "chosen", libraries })] });
		await show();
		const text = screen.text();
		for (const part of ["What may this device see?", "Only what I choose", "PhotosCan editYou chose this", "HomeCan viewEvery paired device has this here"]) {
			expect(text).toContain(part);
		}
		expect(text).not.toContain("Papers");
		await screen.press("Change");
		expect(router.push).toHaveBeenCalledWith({ pathname: "/device-access", params: { id: "desk" } });
	});

	test("a device without an answer waits for one, and a long list is cut", async () => {
		queries.set("access.devices", { data: [device("Desk", { introduced: true })] });
		await show();
		expect(screen.text()).toContain("Waiting for your answer");
		expect(screen.text()).toContain("Another device introduced it. It sees nothing before you answer.");
		expect(screen.button("Choose what it sees")).toBeDefined();
		const libraries = Array.from({ length: 7 }, (_, index) => library(`Library ${index}`, { role: "viewer", given: "viewer" }));
		queries.set("access.devices", { data: [device("Desk", { choice: "chosen", libraries })] });
		await show();
		expect(screen.text()).toContain("Library 4");
		expect(screen.text()).not.toContain("Library 5");
		expect(screen.text()).toContain("and 2 more");
	});

	test("tells an older core and a phone without networking apart from a device that sees nothing", async () => {
		await show();
		expect(screen.text()).toContain("What may this device see?Loading");
		queries.set("access.devices", { error: new Error("Unknown method: query:access.devices") });
		await show();
		expect(screen.text()).toContain("WingDrive needs an update before it can show who may see what.");
		queries.set("access.devices", { error: new Error("Internal error: Networking not initialized") });
		await show();
		expect(screen.text()).toContain("Networking is off on this phone.");
		expect(screen.text()).not.toContain("It sees no library now.");
		queries.set("access.devices", { data: [device("Desk", { choice: "nothing" })] });
		await show();
		expect(screen.text()).toContain("Nothing, only Wingdrop");
		expect(screen.text()).toContain("It sees no library now.");
	});

	test("this phone has no peer operations and shows its own network state", async () => {
		setRouteParams({ id: "phone" });
		queries.set("network.status", { data: { running: false } });
		await show();
		expect(screen.statuses()[0]).toEqual({ severity: "error", label: "P2P is on but not running. Restart the app." });
		for (const text of ["Send files", "Unpair", SWITCH, "What may this device see?"]) expect(screen.text()).not.toContain(text);
		expect(screen.text()).toContain("Browse files");
	});

	test("unpairs after confirmation and leaves; a device already gone is explained", async () => {
		await show();
		await screen.press("Unpair device");
		expect(mutateAsync).not.toHaveBeenCalled();
		await screen.confirmAlert("Unpair");
		expect(mutateAsync).toHaveBeenCalledWith("network.device.revoke", { device_id: "desk", remove_from_library: false });
		expect(router.back).toHaveBeenCalledTimes(1);
		setRouteParams({ id: "gone" });
		await show();
		expect(screen.text()).toContain("This device is no longer paired");
	});
});

describe("Automatic receiving", () => {
	test("keeps the switch disabled until it knows the receiving policy", async () => {
		queries.set("config.app.get", { data: undefined });
		await show();
		expect(screen.switch(SWITCH).disabled).toBe(true);
	});

	test("is off by default and turns on only after the person confirms", async () => {
		await show();
		expect(screen.switch(SWITCH).checked).toBe(false);
		await screen.toggle(SWITCH);
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(alert.mock.lastCall?.slice(0, 2)).toEqual([
			"Accept files automatically?", "Anyone using Desk can save files in Downloads without asking. Turn this off in the device profile to require approval again.",
		]);
		expect(screen.switch(SWITCH).checked).toBe(false);
		await screen.confirmAlert("Turn on");
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.trust", { device_id: "desk", auto_accept: true });
	});

	test("turns off at once", async () => {
		trust({ auto_accept: true });
		await show();
		await screen.toggle(SWITCH);
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.trust", { device_id: "desk", auto_accept: false });
	});

	test("keeps showing the stored choice when the change fails", async () => {
		trust({ auto_accept: true });
		await show();
		mutateAsync.mockRejectedValueOnce(new Error("Storage failure"));
		await screen.toggle(SWITCH);
		expect(alert).toHaveBeenLastCalledWith("Could not change automatic receiving", "Storage failure");
		await act(async () => {});
		expect(screen.switch(SWITCH).checked).toBe(true);
	});

	test("shows when receiving is off in Settings", async () => {
		config({ enabled: false });
		trust({ auto_accept: true });
		await show();
		expect(screen.switch(SWITCH)).toMatchObject({ checked: false, disabled: true });
		expect(screen.text()).toContain("Receiving with Wingdrop is off in Settings");
	});
});
