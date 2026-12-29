import { afterEach, describe, expect, test } from "bun:test";
import { alert, router, screen } from "../../__fixtures__/screenTest";
import { jobControls, jobsData, mutateAsync, queries, registerScreenTest } from "../../__fixtures__/screenClient";
import { drop, sendJob, sentTo } from "../../__fixtures__/wingdrop";
import { useWingdropStore } from "../../stores/wingdrop";

registerScreenTest();
afterEach(() => useWingdropStore.getState().reset());

const { WingdropTransfers } = await import("./WingdropTransfers");

describe("Wingdrop transfers", () => {
	test("shows nothing when there are none", async () => {
		await screen.render(<WingdropTransfers />);
		expect(screen.text()).toBe("");
	});

	test("cancels each direction through its own owner and reports a refusal", async () => {
		queries.set("network.wingdrop.incoming", { data: [drop("in", "receiving", { received_bytes: 1024 })] });
		jobsData.jobs = [sendJob("out")];
		useWingdropStore.getState().trackSend("out", sentTo("Laptop"));
		await screen.render(<WingdropTransfers />);
		expect(screen.text()).toContain("1.0 KB / 2.0 KB");
		expect(document.querySelector('[aria-label="From Desk"]')?.getAttribute("aria-valuenow")).toBe("50");

		mutateAsync.mockRejectedValueOnce(new Error("This drop no longer exists"));
		await screen.press("Cancel: From Desk");
		expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.cancel", { drop_id: "in" });
		expect(alert).toHaveBeenLastCalledWith("Could not cancel the transfer", "This drop no longer exists");
		await screen.press("Cancel: To Laptop");
		expect(jobControls.cancel).toHaveBeenCalledWith("out");
	});

	test("a paused drop says why it stands still and how far it is", async () => {
		queries.set("network.wingdrop.incoming", { data: [drop("in", "paused", { received_bytes: 1024 })] });
		await screen.render(<WingdropTransfers />);
		expect(screen.text()).toContain("Paused until Desk is back, 1.0 KB / 2.0 KB");
	});

	test("brings back an offer put aside", async () => {
		queries.set("network.wingdrop.incoming", { data: [drop("a")] });
		useWingdropStore.getState().snooze("a");
		await screen.render(<WingdropTransfers />);
		await screen.press("Review: From Desk");
		expect(useWingdropStore.getState().snoozed).toEqual([]);
	});

	test("opens the folder of received files on this phone", async () => {
		queries.set("core.status", { data: { device_info: { slug: "phone" } } });
		queries.set("devices.list", { data: [
			{ id: "other", slug: "phone", is_current: false },
			{ id: "mine", slug: "my-phone", is_current: true },
		] });
		queries.set("network.wingdrop.incoming", { data: [drop("a", "completed", { destinations: ["/data/Wingdrop/report.pdf"] })] });
		await screen.render(<WingdropTransfers />);
		await screen.press("Show: From Desk");
		expect(router.push).toHaveBeenCalledWith({
			pathname: "/explorer",
			params: { type: "path", path: JSON.stringify({ Physical: { device_slug: "my-phone", path: "/data/Wingdrop" } }) },
		});
	});

	test("a finished drop has no button to its folder while no library is open", async () => {
		queries.set("core.status", { data: { device_info: { slug: "phone" } } });
		queries.set("network.wingdrop.incoming", { data: [drop("a", "completed", { destinations: ["/data/Wingdrop/report.pdf"] })] });
		await screen.render(<WingdropTransfers />);
		expect(screen.text()).toContain("From Desk");
		expect(() => screen.button("Show: From Desk")).toThrow();
	});
});
