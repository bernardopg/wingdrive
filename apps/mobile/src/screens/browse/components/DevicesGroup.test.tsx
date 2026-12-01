import { describe, expect, test } from "bun:test";
import { screen } from "../../../__fixtures__/screenTest";
import { registerScreenTest, queries, queryNormalized } from "../../../__fixtures__/screenClient";

registerScreenTest();

const { DevicesGroup, DEVICE_STATUS_REFRESH_MS } = await import("./DevicesGroup");

describe("Browse devices", () => {
	test("names each device's state and reads the list again on a timer", async () => {
		queries.set("devices.list", { data: [
			{ id: "self", name: "Phone", is_current: true, is_connected: false },
			{ id: "desk", name: "Desk", is_current: false, is_connected: true },
			{ id: "nas", name: "Shelf", is_current: false, is_connected: false },
		] });
		await screen.render(<DevicesGroup />);
		const text = screen.text();
		expect(text).toContain("This device");
		expect(text).toContain("Online");
		expect(text).toContain("Offline");
		// A device that connected before sync delivered its row sends no later event.
		expect(queryNormalized).toHaveBeenCalledWith(expect.objectContaining({
			query: "devices.list", refetchInterval: DEVICE_STATUS_REFRESH_MS,
		}));
	});
});
