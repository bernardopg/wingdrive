import { act } from "react";
import { describe, expect, test } from "bun:test";
import { alert, screen } from "../../__fixtures__/screenTest";
import { mutateAsync, queries, registerScreenTest } from "../../__fixtures__/screenClient";
import { diskFiles, moveError, pickDocuments, pickNext } from "../../__fixtures__/fileSystem";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();

const { useWingdropSend } = await import("./useWingdropSend");
const { stagedName } = await import("./pickedFiles");
const { SendToSheet } = await import("./SendToSheet");

const desk = { id: "desk", name: "Desk", deviceType: "Laptop" };
let sender: ReturnType<typeof useWingdropSend>;
function Sender() {
	sender = useWingdropSend();
	return null;
}

async function pickAndSend() {
	await screen.render(<Sender />);
	await act(async () => sender.pickAndSend(desk));
	const { sent } = useWingdropStore.getState();
	useWingdropStore.getState().reset();
	return sent;
}

describe("sending picked files", () => {
	test("sends copies that keep their own names, also when two are the same", async () => {
		pickNext("férias 100%.jpg", "férias 100%.jpg");
		mutateAsync.mockResolvedValueOnce({ id: "job" });
		const sent = await pickAndSend();
		const [method, input] = mutateAsync.mock.lastCall ?? [];
		expect(method).toBe("network.wingdrop.send");
		const { device_id, paths } = input as { device_id: string; paths: { Physical: { device_slug: string; path: string } }[] };
		expect(device_id).toBe("desk");
		expect(paths.map(({ Physical }) => Physical.device_slug)).toEqual(["local", "local"]);
		expect(paths.map(({ Physical }) => Physical.path.replace(/outgoing\/[^/]+/, "outgoing/STAGE"))).toEqual([
			"/cache/wingdrop-outgoing/STAGE/0/férias 100%.jpg",
			"/cache/wingdrop-outgoing/STAGE/1/férias 100%.jpg",
		]);
		expect(sent.job).toMatchObject({ deviceId: "desk", deviceName: "Desk", fileCount: 2, stage: expect.any(String) });
		expect(diskFiles.size).toBe(2);
	});

	test("cancelling the picker sends nothing", async () => {
		expect(await pickAndSend()).toEqual({});
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(alert).not.toHaveBeenCalled();
	});

	test("a refused send says why and leaves no copies", async () => {
		pickNext("a.txt");
		mutateAsync.mockRejectedValueOnce(new Error("Choose another device"));
		expect(await pickAndSend()).toEqual({});
		expect(alert).toHaveBeenLastCalledWith("Could not send to Desk", "Choose another device");
		expect(diskFiles.size).toBe(0);
	});

	test("a file that cannot be read is reported and not sent", async () => {
		pickNext("a.txt");
		moveError.current = new Error("No space left on device");
		await pickAndSend();
		expect(alert).toHaveBeenLastCalledWith("Could not read the files", "No space left on device");
		pickDocuments.mockRejectedValueOnce(new Error("Picker unavailable"));
		await pickAndSend();
		expect(alert).toHaveBeenLastCalledWith("Could not read the files", "Picker unavailable");
		expect(mutateAsync).not.toHaveBeenCalled();
	});

	test("a provider's name always becomes one safe path component", () => {
		expect(stagedName("a/b\\c.txt", 0)).toBe("a_b_c.txt");
		expect(stagedName("..", 1)).toBe("file-2");
		expect(stagedName(null, 0)).toBe("file-1");
	});
});

describe("choosing a device for a file of the phone", () => {
	const show = () => screen.render(<SendToSheet path="/sdcard/a.txt" name="a.txt" onClose={() => {}} />);

	test("lists connected devices and sends the file where it is", async () => {
		queries.set("network.devices.list", { data: { devices: [{ id: "tab", name: "Tablet" }, desk], total: 2, connected: 2 } });
		mutateAsync.mockResolvedValueOnce({ id: "job" });
		await show();
		await screen.press("Desk");
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.send", {
			device_id: "desk", paths: [{ Physical: { device_slug: "local", path: "/sdcard/a.txt" } }],
		});
		expect(useWingdropStore.getState().sent.job.stage).toBeUndefined();
		useWingdropStore.getState().reset();
	});

	test("says when no device is connected, apart from still loading or a failed read", async () => {
		await show();
		expect(screen.text()).toContain("Loading");
		queries.set("network.devices.list", { error: new Error("Network unavailable") });
		await show();
		expect(screen.text()).toContain("Network unavailable");
		queries.set("network.devices.list", { data: { devices: [], total: 0, connected: 0 } });
		await show();
		expect(screen.text()).toContain("No paired device is connected");
	});
});
