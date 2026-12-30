import { beforeEach, describe, expect, mock, test } from "bun:test";
import { alert, copyText, failCameraMount, requestCamera, scanQR, screen } from "../__fixtures__/screenTest";
import { registerScreenTest, mutate, mutations, queries, reset } from "../__fixtures__/screenClient";
import { useAccessStore } from "../stores/access";

registerScreenTest();

const { PairingPanel } = await import("./PairingPanel");
const code = "brave-lion-sunset-river-eagle-mountain";
const qr = JSON.stringify({ words: code, node_id: "remote-node" });
const close = mock<() => void>();
const asked = () => useAccessStore.getState().asked;

beforeEach(() => {
	close.mockClear();
	useAccessStore.setState({ quiet: ["desk", "tablet"], asked: [] });
});

describe("pairing panel", () => {
	test("generates, displays and copies a code, then cancels its session when switching tabs", async () => {
		await screen.render(<PairingPanel isOpen onClose={close} />);
		await screen.press("Generate Pairing Code");
		expect(mutate).toHaveBeenCalledWith("network.pair.generate", {}, undefined);

		mutations.set("network.pair.generate", { data: { code, qr_json: qr } });
		queries.set("network.pair.status", { data: { sessions: [{ id: "session-1", state: "Authenticating" }] } });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(screen.text()).toContain(qr);
		expect(screen.text()).toContain("Authenticating device...");
		await screen.press("Copy Code");
		expect(copyText).toHaveBeenCalledWith(code);
		expect(alert).toHaveBeenCalledWith("Copied", "Pairing code copied to clipboard");

		await screen.press("Join with Code");
		expect(mutate).toHaveBeenLastCalledWith("network.pair.cancel", { session_id: "session-1" }, undefined);
		expect(reset.mock.calls).toEqual([["network.pair.generate"], ["network.pair.join"]]);
		expect(screen.text()).toContain("Enter pairing code");
		expect(close).not.toHaveBeenCalled();
	});

	test("ends with the question about the new device, on both sides of the pairing", async () => {
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		expect(asked()).toEqual([]);
		mutations.set("network.pair.join", { isSuccess: true, data: { paired_device_id: "desk", device_name: "Desk" } });
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		expect(asked()).toEqual(["desk"]);
		await screen.unmount();

		mutations.clear();
		queries.set("network.pair.status", { data: { sessions: [{ id: "s", state: "Authenticating", remote_device_id: "tablet" }] } });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(asked()).toEqual(["desk"]);
		queries.set("network.pair.status", { data: { sessions: [{ id: "s", state: "Completed", remote_device_id: "tablet" }] } });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		// The status is read every second. The person is asked once.
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(asked()).toEqual(["desk", "tablet"]);
		expect(useAccessStore.getState().quiet).toEqual([]);
	});

	test("follows the session of its own code, and not one that was left behind", async () => {
		mutations.set("network.pair.generate", { data: { code, qr_json: qr, session_id: "own" } });
		const left = { id: "left", state: "WaitingForConnection", remote_device_id: null };
		queries.set("network.pair.status", { data: { sessions: [left, { id: "own", state: "Completed", remote_device_id: "desk" }] } });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(screen.text()).toContain("Pairing successful!");
		expect(asked()).toEqual(["desk"]);
	});

	test("trims the optional node ID on manual submission and displays a failed join", async () => {
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		expect(screen.button("Join").getAttribute("aria-disabled")).toBe("true");
		await screen.enter("brave-lion-sunset-river-eagle-mountain...", `  ${code}  `);
		await screen.enter("For cross-network pairing", " remote-node ");
		await screen.press("Join");
		expect(mutate).toHaveBeenCalledWith(
			"network.pair.join", { code: `  ${code}  `, node_id: "remote-node" }, undefined,
		);

		mutations.set("network.pair.join", { isError: true, error: new Error("Pairing code expired") });
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		expect(screen.text()).toContain("Failed to join");
		expect(screen.text()).toContain("Pairing code expired");
	});

	test("keeps the manual pairing input when the camera cannot start", async () => {
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		await screen.enter("brave-lion-sunset-river-eagle-mountain...", code);
		await screen.enter("For cross-network pairing", "remote-node");
		await screen.press("Scan QR Code");
		await failCameraMount();
		expect(screen.text()).not.toContain("Point camera at QR code");
		expect(alert).toHaveBeenCalledWith("Camera Permission", "Camera unavailable. Enter the pairing code manually.");
		expect(close).not.toHaveBeenCalled();
		expect(mutate).not.toHaveBeenCalled();
		await screen.press("Join");
		expect(mutate).toHaveBeenCalledWith("network.pair.join", { code, node_id: "remote-node" }, undefined);
	});

	test("handles camera permission denial and accepts a valid scan after a malformed code", async () => {
		requestCamera.mockResolvedValueOnce({ granted: false });
		await screen.render(<PairingPanel isOpen initialMode="join" onClose={close} />);
		await screen.press("Scan QR Code");
		expect(alert).toHaveBeenCalledWith("Camera Permission", "Camera access is required to scan QR codes");
		expect(screen.text()).not.toContain("Point camera at QR code");
		await screen.press("Scan QR Code");
		expect(screen.text()).toContain("Point camera at QR code");

		await scanQR("{}");
		expect(mutate).not.toHaveBeenCalled();
		expect(screen.text()).toContain("Point camera at QR code");
		await scanQR(qr, qr);
		expect(mutate).toHaveBeenCalledTimes(1);
		expect(mutate).toHaveBeenCalledWith("network.pair.join", { code: qr, node_id: "remote-node" }, undefined);
		expect(screen.text()).not.toContain("Point camera at QR code");
	});

	test("displays pending generation, then its error and lets the user close the panel", async () => {
		mutations.set("network.pair.generate", { isPending: true });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(screen.button("Generating...").getAttribute("aria-disabled")).toBe("true");

		mutations.set("network.pair.generate", { isError: true, error: new Error("Network unavailable") });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		expect(screen.text()).toContain("Failed to generate code");
		expect(screen.text()).toContain("Network unavailable");
		await screen.press("✕");
		expect(close).toHaveBeenCalledTimes(1);
	});
});
