import { afterEach, describe, expect, test } from "bun:test";
import type { WingdropHistoryEntry } from "@wingdrive/ts-client";
import { alert, router, screen } from "../../__fixtures__/screenTest";
import { mutateAsync, queries, query, registerScreenTest } from "../../__fixtures__/screenClient";
import { endedDrop } from "../../__fixtures__/wingdrop";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();
afterEach(() => useWingdropStore.getState().reset());

const { WingdropHistoryScreen } = await import("./WingdropHistoryScreen");

async function show(...entries: WingdropHistoryEntry[]) {
	queries.set("network.wingdrop.history", { data: { entries, total: entries.length, next: null } });
	await screen.render(<WingdropHistoryScreen />);
}

describe("Wingdrop history screen", () => {
	test("says how drops ended in both directions", async () => {
		await show(
			endedDrop("a"),
			endedDrop("b", { direction: "received", result: "failed", cause: "interrupted", arrived_files: 2 }),
		);
		expect(screen.text()).toContain("To Desk");
		expect(screen.text()).toContain("From Desk");
		expect(screen.statuses()).toEqual([
			{ severity: "ok", label: "Delivered" },
			{ severity: "error", label: "WingDrive closed before the transfer ended, 2 of 3 files arrived" },
		]);
	});

	test("lists the files and sends only the missing ones", async () => {
		queries.set("network.wingdrop.history_files", {
			data: {
				files: [
					{ name: "trip/b.jpg", path: "/p/trip/b.jpg", size: 1, arrived: false, exists: true },
					{ name: "trip/a.jpg", path: "/p/trip/a.jpg", size: 1, arrived: true, exists: false },
				],
				total: 60,
				unlisted: 1,
			},
		});
		await show(endedDrop("a", { result: "failed", cause: "unreachable", arrived_files: 1, can_retry: true }));
		await screen.press("Show files: trip and 1 more");
		expect(screen.text()).toContain("Did not arrive");
		expect(screen.text()).toContain("Moved or deleted");
		expect(screen.text()).toContain("and 59 more");
		await screen.press("Show more");
		expect(query.mock.calls.findLast(([method]) => method === "network.wingdrop.history_files")?.[1]).toMatchObject({
			drop_id: "a", limit: 200,
		});

		mutateAsync.mockResolvedValueOnce({ job: { id: "job" }, drop_id: "again", gone_files: 1 });
		await screen.press("Send missing files: trip and 1 more");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.wingdrop.retry", { drop_id: "a" });
		expect(useWingdropStore.getState().sent.job).toMatchObject({ deviceId: "desk", fileCount: 1 });
		expect(alert).toHaveBeenLastCalledWith("1 file is not on this phone any more, so it is not sent");

		mutateAsync.mockRejectedValueOnce(new Error("This drop has nothing left to send"));
		await screen.press("Send missing files: trip and 1 more");
		expect(alert).toHaveBeenLastCalledWith("Could not send again", "This drop has nothing left to send");
	});

	test("opens the folder of what is still there", async () => {
		queries.set("core.status", { data: { device_info: { slug: "phone" } } });
		queries.set("devices.list", { data: [
			{ id: "other", slug: "phone", is_current: false },
			{ id: "mine", slug: "my-phone", is_current: true },
		] });
		await show(endedDrop("a", { direction: "received" }));
		await screen.press("Show: trip and 1 more");
		expect(router.push).toHaveBeenCalledWith({
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify({ Physical: { device_slug: "my-phone", path: "/data" } }) },
		});
	});

	test("lists the drops without a library, and has no button to a folder", async () => {
		queries.set("core.status", { data: { device_info: { slug: "phone" } } });
		queries.set("network.wingdrop.history_files", { data: { files: [], total: 0, unlisted: 0 } });
		await show(endedDrop("a", { direction: "received" }));
		expect(screen.text()).toContain("From Desk");
		expect(() => screen.button("Show: trip and 1 more")).toThrow();
		await screen.press("Show files: trip and 1 more");
		await screen.press("Remove from history");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.wingdrop.clear_history", { drop_id: "a" });
		expect(router.push).not.toHaveBeenCalled();
	});

	test("clears only after a confirmation, and removes one entry at once", async () => {
		queries.set("network.wingdrop.history_files", { data: { files: [], total: 0, unlisted: 0 } });
		await show(endedDrop("a"));
		await screen.press("Clear history");
		expect(mutateAsync).not.toHaveBeenCalled();
		await screen.confirmAlert("Clear history");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.wingdrop.clear_history", { drop_id: null });

		await screen.press("Show files: trip and 1 more");
		mutateAsync.mockRejectedValueOnce(new Error("Core away"));
		await screen.press("Remove from history");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.wingdrop.clear_history", { drop_id: "a" });
		expect(alert).toHaveBeenLastCalledWith("Could not clear the history", "Core away");
	});

	test("tells an empty history from one that cannot be read, and goes back", async () => {
		await show();
		expect(screen.text()).toContain("Nothing sent or received yet");
		expect(() => screen.button("Clear history")).toThrow();
		queries.set("network.wingdrop.history", { error: new Error("Core away") });
		await screen.render(<WingdropHistoryScreen />);
		expect(screen.text()).toContain("Core away");
		await screen.press("Go back");
		expect(router.back).toHaveBeenCalledTimes(1);
	});
});
