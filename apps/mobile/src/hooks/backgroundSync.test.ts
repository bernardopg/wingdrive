import { describe, expect, test } from "bun:test";
import type { BackgroundSyncState } from "wing-mobile-core";
import { BackgroundSyncRefused, backgroundSyncHints, needsNotificationPrompt, updateBackgroundSync } from "./backgroundSync";

const on: BackgroundSyncState = {
	supported: true,
	enabled: true,
	running: true,
	unrestrictedBattery: true,
	notificationsAllowed: true,
};

describe("backgroundSyncHints", () => {
	test("asks nothing when everything is allowed", () => {
		expect(backgroundSyncHints(on)).toEqual([]);
	});

	test("asks for battery and notifications while they are restricted", () => {
		expect(
			backgroundSyncHints({ ...on, unrestrictedBattery: false, notificationsAllowed: false }),
		).toEqual(["battery", "notifications"]);
	});

	test("asks nothing while background sync is off or unsupported", () => {
		const restricted = { ...on, unrestrictedBattery: false, notificationsAllowed: false };
		expect(backgroundSyncHints({ ...restricted, enabled: false })).toEqual([]);
		expect(backgroundSyncHints({ ...restricted, supported: false })).toEqual([]);
	});
});

describe("a service Android refused", () => {
	test("is reported first, and only once Android gave a reason", () => {
		// Right after the switch the service has not reported yet: not a failure.
		expect(backgroundSyncHints({ ...on, running: false })).toEqual([]);
		expect(backgroundSyncHints({ ...on, running: false, lastError: null })).toEqual([]);
		expect(
			backgroundSyncHints({ ...on, running: false, lastError: "not allowed", unrestrictedBattery: false }),
		).toEqual(["stopped", "battery"]);
		// A stale reason does not matter once the service runs.
		expect(backgroundSyncHints({ ...on, running: true, lastError: "not allowed" })).toEqual([]);
	});

	test("turning it on fails with the reason and reports the switch as off", async () => {
		let state: BackgroundSyncState = { ...on, enabled: false, running: false };
		const core = {
			getBackgroundSync: () => state,
			setBackgroundSync: () => {
				// Android refused: the native side keeps the choice off.
				state = { ...state, enabled: false, lastError: "startForegroundService not allowed" };
				return false;
			},
		};
		const refusal = await updateBackgroundSync(true, "android", 30, core, async () => "granted").catch((error) => error);
		expect(refusal).toBeInstanceOf(BackgroundSyncRefused);
		expect(refusal.message).toBe("startForegroundService not allowed");
		expect(refusal.state.enabled).toBe(false);
	});

	test("turning it off never counts as a refusal", async () => {
		const state: BackgroundSyncState = { ...on, enabled: false, running: false };
		const core = { getBackgroundSync: () => state, setBackgroundSync: () => false };
		expect(await updateBackgroundSync(false, "android", 35, core, async () => "granted")).toEqual(state);
	});
});

describe("needsNotificationPrompt", () => {
	test("prompts on Android 13 and later only", () => {
		expect(needsNotificationPrompt("android", 33)).toBe(true);
		expect(needsNotificationPrompt("android", 36)).toBe(true);
		expect(needsNotificationPrompt("android", 32)).toBe(false);
		expect(needsNotificationPrompt("ios", 36)).toBe(false);
	});
});

describe("updateBackgroundSync", () => {
	test("waits for the Android permission decision and runs when notifications are denied", async () => {
		const permission = Promise.withResolvers<string>();
		let state = { ...on, enabled: false, running: false, notificationsAllowed: false };
		const core = {
			getBackgroundSync: () => state,
			setBackgroundSync: (enabled: boolean) => {
				state = { ...state, enabled, running: enabled };
				return state.running;
			},
		};

		const update = updateBackgroundSync(true, "android", 33, core, () => permission.promise);
		expect(state.running).toBe(false);
		permission.resolve("denied");

		expect(await update).toMatchObject({ enabled: true, running: true, notificationsAllowed: false });
		expect(backgroundSyncHints(state)).toEqual(["notifications"]);
	});

	test("turns the service off without asking for permission or relying on a cached state", async () => {
		let state = on;
		const core = {
			getBackgroundSync: () => state,
			setBackgroundSync: (enabled: boolean) => {
				state = { ...state, enabled, running: false };
				return state.running;
			},
		};
		const result = await updateBackgroundSync(false, "android", "36", core, async () => {
			throw new Error("Disabling should not request permission");
		});

		expect(result).toMatchObject({ enabled: false, running: false });
		expect(backgroundSyncHints(result)).toEqual([]);
	});
});
