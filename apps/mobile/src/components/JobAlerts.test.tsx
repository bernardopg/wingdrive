import { act } from "react";
import { afterEach, describe, expect, test } from "bun:test";
import { DEFAULT_NOTIFICATIONS, type ExtendedJobListItem, type JobOutput } from "@wingdrive/ts-client";
import { changeAppState, permission, screen } from "../__fixtures__/screenTest";
import { jobsData, jobsHook, queries, registerScreenTest } from "../__fixtures__/screenClient";
import { nativeModule } from "../__fixtures__/nativeModule";
import { storage } from "../stores/__fixtures__/asyncStorage";

registerScreenTest();

const { JobAlerts } = await import("./JobAlerts");

afterEach(() => storage.clear());

function job(id: string, name: string, action?: { action_type: string; context?: unknown }): ExtendedJobListItem {
	return {
		id,
		name,
		status: "running",
		progress: 0,
		device_id: "phone",
		action_type: action?.action_type ?? null,
		action_context: action ? { action_input: null, context: null, ...action } : null,
		created_at: "2026-12-23T12:00:00Z",
	} as unknown as ExtendedJobListItem;
}

async function mount(jobs: ExtendedJobListItem[], notifications: unknown = DEFAULT_NOTIFICATIONS) {
	jobsData.jobs = jobs;
	queries.set("config.app.get", { data: { notifications } });
	await screen.render(<JobAlerts />);
}

const complete = (id: string, type: string) =>
	act(async () => jobsHook.mock.lastCall?.[0].onJobCompleted?.(id, type, {} as JobOutput));

describe("Job alerts", () => {
	test("announces a task that ends outside the app once, with what it worked on", async () => {
		await mount([job("a", "file_copy", { action_type: "files.copy", context: { location_name: "Photos" } })]);
		await changeAppState("background");
		await complete("a", "file_copy");
		await complete("a", "file_copy");
		expect(nativeModule.showNotification.mock.calls).toEqual([
			[{ id: "a", title: "Task finished", body: "Copying Files · Photos", sound: true }],
		]);
	});

	test("announces a failure", async () => {
		await mount([job("a", "delete_files")]);
		await changeAppState("background");
		await act(async () => jobsHook.mock.lastCall?.[0].onJobFailed?.("a"));
		expect(nativeModule.showNotification.mock.lastCall?.[0].title).toBe("Task failed");
	});

	test("follows the switches of the task's category", async () => {
		const categories = {
			...DEFAULT_NOTIFICATIONS.categories,
			transfers: { notify: true, sound: false },
			deletions: { notify: false, sound: true },
		};
		await mount([job("a", "file_copy"), job("b", "delete_files")], { ...DEFAULT_NOTIFICATIONS, categories });
		await changeAppState("background");
		await complete("a", "file_copy");
		await complete("b", "delete_files");
		expect(nativeModule.showNotification).toHaveBeenCalledTimes(1);
		expect(nativeModule.showNotification.mock.lastCall?.[0]).toMatchObject({ id: "a", sound: false });
	});

	test("says nothing about work the core started by itself", async () => {
		await mount([job("a", "indexer")]);
		await changeAppState("background");
		await complete("a", "indexer");
		expect(nativeModule.showNotification).not.toHaveBeenCalled();
	});

	test("in the open app it asks for the permission once, after the first task of the person", async () => {
		nativeModule.notificationsAllowed.mockResolvedValue(false);
		await mount([job("a", "indexer"), job("b", "file_copy"), job("c", "file_copy")]);
		await complete("a", "indexer");
		expect(permission).not.toHaveBeenCalled();
		await complete("b", "file_copy");
		await complete("c", "file_copy");
		expect(permission).toHaveBeenCalledTimes(1);
		expect(nativeModule.showNotification).not.toHaveBeenCalled();
	});
});
