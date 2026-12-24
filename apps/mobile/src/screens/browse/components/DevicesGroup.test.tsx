import { describe, expect, test } from "bun:test";
import { router, screen } from "../../../__fixtures__/screenTest";
import { registerScreenTest, queries } from "../../../__fixtures__/screenClient";

registerScreenTest();

const { DevicesGroup } = await import("./DevicesGroup");

describe("Browse devices", () => {
	test("names each device's state as the network screen does", async () => {
		queries.set("devices.list", { data: [
			{ id: "self", name: "Phone", is_current: true, is_connected: false },
			{ id: "desk", name: "Desk", is_current: false, is_connected: true },
			{ id: "nas", name: "Shelf", is_current: false, is_connected: false },
		] });
		queries.set("network.devices.list", { data: { devices: [
			{ id: "desk", name: "Desk", isConnected: true, health: { severity: "ok", reasons: [] } },
			{ id: "nas", name: "Shelf", isConnected: true, health: { severity: "warning", reasons: ["low_space"] } },
		] } });
		await screen.render(<DevicesGroup />);
		for (const text of ["This device", "Connected", "Little space left for files on that device"]) {
			expect(screen.text()).toContain(text);
		}
	});
	test("a tap browses the device and a long press opens its details", async () => {
		queries.set("devices.list", { data: [{ id: "desk", name: "Desk", is_connected: true }] });
		await screen.render(<DevicesGroup />);
		await screen.press("Desk");
		expect(router.push).toHaveBeenLastCalledWith({
			pathname: "/explorer", params: { type: "view", view: "device", id: "desk" },
		});
		await screen.longPress("Desk");
		expect(router.push).toHaveBeenLastCalledWith({ pathname: "/device", params: { id: "desk" } });
	});
});
