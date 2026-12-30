import { beforeEach, describe, expect, mock, test } from "bun:test";
import type { PairingSessionSummary } from "@wingdrive/ts-client";
import { alert, copyText, failCameraMount, requestCamera, scanQR, screen } from "../__fixtures__/screenTest";
import { registerScreenTest, mutate, mutations, queries, reset } from "../__fixtures__/screenClient";
import { useAccessStore } from "../stores/access";

registerScreenTest();

const { PairingPanel } = await import("./PairingPanel");
const code = "brave-lion-sunset-river-eagle-mountain";
const qr = JSON.stringify({ words: code, node_id: "remote-node" });
const close = mock<() => void>();
const asked = () => useAccessStore.getState().asked;

type Session = Pick<PairingSessionSummary, "id" | "state"> & Partial<PairingSessionSummary>;
/** The sessions that the core lists now. */
const status = (...sessions: Session[]) => queries.set("network.pair.status", { data: { sessions } });

beforeEach(() => {
	close.mockClear();
	status();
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

	describe("sessions that the core still lists when the panel opens", () => {
		const done: Session = { id: "earlier", state: "Completed", remote_device_id: "desk" };
		const show = (mode: "generate" | "join") => screen.render(<PairingPanel isOpen initialMode={mode} onClose={close} />);

		test.each(["generate", "join"] as const)("an earlier pairing is not one of now, with %s", async (mode) => {
			status(done);
			await show(mode);
			await show(mode);
			expect(screen.text()).not.toContain("Pairing successful!");
			// The person closed this question. It must not come back.
			expect(asked()).toEqual([]);
			expect(useAccessStore.getState().quiet).toEqual(["desk", "tablet"]);
		});

		test("a code that was left behind does not lock the form of the other tab", async () => {
			status({ id: "left", state: "WaitingForConnection" });
			await show("join");
			await screen.enter("brave-lion-sunset-river-eagle-mountain...", code);
			expect(screen.text()).not.toContain("Processing...");
			await screen.press("Join");
			expect(mutate).toHaveBeenCalledWith("network.pair.join", { code, node_id: null }, undefined);
			status({ id: "left", state: "WaitingForConnection" }, { id: "own", state: "Connecting" });
			await show("join");
			expect(screen.text()).toContain("Finding device...");
		});

		test("an earlier failure is not shown again, and a second try with the same code is followed", async () => {
			const failed: Session = { id: "same", state: { Failed: { reason: "Connection lost" } } };
			status(done, failed);
			await show("join");
			expect(screen.text()).not.toContain("Pairing failed");
			status(done, { id: "same", state: "Authenticating" });
			await show("join");
			expect(screen.text()).toContain("Authenticating...");
			status(done, { id: "same", state: "Completed", remote_device_id: "tablet" });
			await show("join");
			expect(asked()).toEqual(["tablet"]);
		});

		test("a code that was left behind and is used now counts", async () => {
			status({ id: "left", state: "WaitingForConnection" });
			await show("generate");
			status({ id: "left", state: "Completed", remote_device_id: "tablet" });
			await show("generate");
			expect(screen.text()).toContain("Pairing successful!");
			expect(asked()).toEqual(["tablet"]);
		});

		test.each([{ isError: true }, { isFetching: true }])("follows none while only the cached list is there: %j", async (unread) => {
			const waiting: Session = { id: "earlier", state: "WaitingForConnection" };
			queries.set("network.pair.status", { data: { sessions: [waiting] }, ...unread });
			await show("join");
			// The first read that ends says that it completed before the panel opened.
			status(done);
			await show("join");
			expect(asked()).toEqual([]);
		});

		test("asks again when it is opened a second time, without what happened in between", async () => {
			await show("generate");
			await screen.render(<PairingPanel isOpen={false} onClose={close} />);
			status(done);
			await show("generate");
			await show("generate");
			expect(screen.text()).not.toContain("Pairing successful!");
			expect(asked()).toEqual([]);
		});
	});

	test("switching tabs ends a code whose session was not listed yet", async () => {
		mutations.set("network.pair.generate", { data: { code, qr_json: qr, session_id: "own" } });
		await screen.render(<PairingPanel isOpen onClose={close} />);
		await screen.press("Join with Code");
		expect(mutate).toHaveBeenLastCalledWith("network.pair.cancel", { session_id: "own" }, undefined);
		expect(reset).toHaveBeenCalledWith("network.pair.generate");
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
