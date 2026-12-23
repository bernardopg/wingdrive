import { act } from "react";
import { describe, expect, test } from "bun:test";
import { DEFAULT_NOTIFICATIONS } from "@wingdrive/ts-client";
import { changeAppState, openSettings, permission, platform, router, screen } from "../../__fixtures__/screenTest";
import { mutate, queries, registerScreenTest } from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";

registerScreenTest();

const { NotificationsScreen } = await import("./NotificationsScreen");

async function show(change: object = {}) {
	queries.set("config.app.get", { data: { notifications: { ...DEFAULT_NOTIFICATIONS, ...change } } });
	await screen.render(<NotificationsScreen />);
}

const tap = (label: string) => act(async () => screen.switch(label).click());

describe("Notifications screen", () => {
	test("changes the notification and the sound of one kind of task", async () => {
		await show();
		await tap("Copy and move: sound");
		expect(mutate).toHaveBeenLastCalledWith(
			"config.app.update",
			{ notifications_categories: [{ category: "transfers", sound: false }] },
			expect.any(Object),
		);
		await tap("Wingdrop: notification");
		expect(mutate).toHaveBeenLastCalledWith(
			"config.app.update",
			{ notifications_categories: [{ category: "wingdrop", notify: false }] },
			expect.any(Object),
		);
	});

	test("switches that depend on one that is off are disabled", async () => {
		await show({ sounds: false });
		expect(screen.switch("Copy and move: sound").disabled).toBe(true);
		expect(screen.switch("Copy and move: notification").disabled).toBe(false);
		await show({ enabled: false });
		expect(screen.switch("Copy and move: notification").disabled).toBe(true);
	});

	test("asks the system when notifications are turned on", async () => {
		await show({ enabled: false });
		await tap("Notifications");
		expect(mutate).toHaveBeenLastCalledWith("config.app.update", { notifications_enabled: true }, expect.any(Object));
		expect(permission).toHaveBeenCalledTimes(1);
	});

	test("shows that the system blocks notifications and leads to where that changes", async () => {
		nativeModule.notificationsAllowed.mockResolvedValue(false);
		nativeModule.requestNotifications.mockResolvedValue(false);
		await show();
		expect(screen.text()).toContain("The system blocks notifications from WingDrive");
		await screen.press("Allow notifications");
		expect(openSettings).toHaveBeenCalledTimes(1);
		nativeModule.notificationsAllowed.mockResolvedValue(true);
		await changeAppState("active");
		expect(screen.text()).not.toContain("The system blocks notifications from WingDrive");
	});

	test("on iOS the native module asks, without Android's prompt", async () => {
		platform.OS = "ios";
		nativeModule.notificationsAllowed.mockResolvedValue(false);
		await show();
		await screen.press("Allow notifications");
		expect(permission).not.toHaveBeenCalled();
		expect(nativeModule.requestNotifications).toHaveBeenCalledTimes(1);
		expect(openSettings).not.toHaveBeenCalled();
	});

	test("goes back", async () => {
		await show();
		await screen.press("Go back");
		expect(router.back).toHaveBeenCalledTimes(1);
	});
});
