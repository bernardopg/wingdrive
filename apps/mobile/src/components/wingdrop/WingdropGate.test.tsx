import { act } from "react";
import { describe, expect, spyOn, test } from "bun:test";
import type { Event, JobOutput, WingdropIncoming } from "@wingdrive/ts-client/generated/types";
import { DEFAULT_NOTIFICATIONS } from "@wingdrive/ts-client";
import { alert, announce, changeAppState, platform, router, screen, screenQueryClient } from "../../__fixtures__/screenTest";
import {
	jobsData, mutate, mutateAsync, queries, registerScreenTest, subscribeFiltered, unsubscribe,
} from "../../__fixtures__/screenClient";
import { nativeModule } from "../../__fixtures__/nativeModule";
import { diskFiles } from "../../__fixtures__/fileSystem";
import { drop, sendJob, sentDrop, sentTo } from "../../__fixtures__/wingdrop";
import { useWingdropStore } from "../../stores/wingdrop";
import { SEND_JOB } from "./wingdropLogic";

registerScreenTest();

const { WingdropGate } = await import("./WingdropGate");

const incoming = ["core", "network.wingdrop.incoming"];

function show(...drops: WingdropIncoming[]) {
	queries.set("network.wingdrop.incoming", { data: drops });
	return screen.render(<WingdropGate />);
}

function emit(event: Event) {
	const listener = subscribeFiltered.mock.lastCall?.[1];
	if (!listener) throw new Error("The gate did not subscribe");
	return act(async () => listener(event));
}

function watchRefreshes() {
	return spyOn(screenQueryClient, "invalidateQueries");
}

/** How many times the received drops were read again. */
function offerReads(refreshes: ReturnType<typeof watchRefreshes>) {
	return refreshes.mock.calls.filter(([filters]) => filters?.queryKey?.[1] === incoming[1]).length;
}

describe("Removed switch for every device", () => {
	test("says once that every device asks again and trusts nobody", async () => {
		queries.set("config.app.get", { data: { wingdrop: { review_senders: true, effective_destination: "/data" } } });
		await show();
		await show();
		expect(alert).toHaveBeenCalledTimes(1);
		expect(mutate).not.toHaveBeenCalled();
		await screen.confirmAlert("Choose devices");
		expect(mutate).toHaveBeenCalledWith("config.app.update", { wingdrop_review_senders: false }, undefined);
		expect(router.navigate).toHaveBeenCalledWith("/network");
		expect(mutateAsync).not.toHaveBeenCalled();
	});
});

describe("Wingdrop offers", () => {
	test("keeps offers actionable when the event subscription fails", async () => {
		subscribeFiltered.mockRejectedValueOnce(new Error("event stream unavailable"));
		const refreshes = watchRefreshes();
		try {
			await show(drop("a", "pending"));
			expect(refreshes).toHaveBeenCalledWith({ queryKey: incoming });
			expect(screen.text()).toContain("Desk wants to send you files");
			await changeAppState("active");
			expect(offerReads(refreshes)).toBe(2);
		} finally {
			refreshes.mockRestore();
		}
	});

	test("asks before receiving and names the sender, the files and their size", async () => {
		await show(drop("a", "pending", {
			offer: {
				file_count: 7,
				total_bytes: 4096,
				items: [
					...[1, 2, 3, 4, 5, 6].map((n) => ({ name: `photo-${n}.jpg`, size: 512, is_dir: false, file_count: 1 })),
					{ name: "Trip", size: 1024, is_dir: true, file_count: 1 },
				],
			},
		}));
		for (const text of ["Desk wants to send you files", "7 files · 4.0 KB", "photo-5.jpg", "and 2 more items"]) {
			expect(screen.text()).toContain(text);
		}
		expect(screen.text()).not.toContain("photo-6.jpg");
	});

	test("says where the files go and how long is left to answer", async () => {
		queries.set("config.app.get", { data: { wingdrop: { effective_destination: "/data/app/Wingdrop" } } });
		await show(drop("a", "pending", { offer: { expires_at: new Date(Date.now() + 119_500).toISOString() } }));
		expect(screen.text()).toContain("Saved in Wingdrop");
		expect(screen.text()).toMatch(/Time left to answer: (2:00|1:59)/);
	});

	test.each([["Accept", true], ["Decline", false]])("%s sends the answer and reads the offers again", async (label, accept) => {
		const refreshes = watchRefreshes();
		try {
			await show(drop("a"));
			refreshes.mockClear();
			await screen.press(label);
			expect(mutateAsync).toHaveBeenCalledWith("network.wingdrop.respond", { drop_id: "a", accept });
			expect(refreshes).toHaveBeenCalledWith({ queryKey: incoming });
		} finally {
			refreshes.mockRestore();
		}
	});

	test("answers once while the core works and lets the person try again after a failure", async () => {
		await show(drop("a"));
		let fail: (error: Error) => void = () => {};
		mutateAsync.mockImplementationOnce(() => new Promise((_resolve, reject) => { fail = reject; }));
		await screen.press("Accept");
		await screen.press("Decline");
		expect(mutateAsync).toHaveBeenCalledTimes(1);
		await act(async () => fail(new Error("Not enough space")));
		expect(screen.text()).toContain("Not enough space");
		await screen.press("Decline");
		expect(mutateAsync).toHaveBeenLastCalledWith("network.wingdrop.respond", { drop_id: "a", accept: false });
	});

	test("putting an offer aside neither declines it nor hides the next one", async () => {
		await show(drop("a"), drop("b", "pending", { offer: { from_device_name: "Laptop", expires_at: "2026-12-22T12:09:00Z" } }));
		await screen.press("Decide later");
		expect(mutateAsync).not.toHaveBeenCalled();
		expect(screen.text()).toContain("Laptop wants to send you files");
		await act(async () => useWingdropStore.getState().review("a"));
		expect(screen.text()).toContain("Desk wants to send you files");
	});

	test("an offer accepted on arrival shows a notice instead of a question", async () => {
		await show();
		await show(drop("a", "receiving", { offer: { auto_accepted: true } }));
		expect(screen.text()).not.toContain("wants to send you files");
		expect(screen.text()).toContain("Receiving 1 file from Desk");
	});

	test("opens above other modals on iOS and announces notices there", async () => {
		platform.OS = "ios";
		await show(drop("a"));
		expect(screen.text()).toContain("Desk wants to send you files");
		await show(drop("a", "expired"));
		expect(announce).toHaveBeenCalledWith("The offer from Desk expired");
	});
});

describe("Wingdrop recovery", () => {
	test("refreshes a previously opened inbox once for each new completion, including a missed event", async () => {
		const refreshes = watchRefreshes();
		const directories = { queryKey: ["query:files.directory_listing"] };
		try {
			await show(drop("a", "completed"));
			refreshes.mockClear();
			await show(drop("a", "completed"), drop("b", "receiving"));
			expect(refreshes).not.toHaveBeenCalledWith(directories);
			await show(drop("a", "completed"), drop("b", "completed"));
			expect(refreshes).toHaveBeenCalledWith(directories);
			refreshes.mockClear();
			await show(drop("b", "completed"), drop("a", "completed"));
			expect(refreshes).not.toHaveBeenCalledWith(directories);
		} finally {
			refreshes.mockRestore();
		}
	});

	test("reads offers again after subscribing, on events and when the app returns", async () => {
		const refreshes = watchRefreshes();
		try {
			await show();
			expect(refreshes).toHaveBeenCalledWith({ queryKey: incoming });
			refreshes.mockClear();
			await emit({ WingdropOffered: { offer: drop("a").offer } });
			await emit({ WingdropUpdated: { drop_id: "a", status: { status: "expired" } } });
			expect(offerReads(refreshes)).toBe(2);
			await changeAppState("background");
			expect(offerReads(refreshes)).toBe(2);
			await changeAppState("active");
			expect(offerReads(refreshes)).toBe(3);
			await emit({ WingdropTrustChanged: { device_id: "desk", auto_accept: true } });
			expect(refreshes).toHaveBeenLastCalledWith({ queryKey: ["core", "network.wingdrop.peers"] });
			await emit({ PairedDevicesChanged: { device_id: "desk" } });
			expect(refreshes).toHaveBeenCalledWith({ queryKey: ["core", "network.devices.list"] });
		} finally {
			refreshes.mockRestore();
		}
		await screen.unmount();
		expect(unsubscribe).toHaveBeenCalledTimes(1);
	});

	test("a finished drop is announced once and its notice opens the transfers", async () => {
		await show(drop("a", "receiving"));
		await show(drop("a", "completed"));
		await show(drop("a", "completed"));
		await screen.press("Received 1 file from Desk");
		expect(router.navigate).toHaveBeenCalledWith("/network");
		expect(screen.text()).toBe("");
	});
});

describe("Wingdrop sends", () => {
	const job = { job_type: SEND_JOB, device_id: "phone" };
	const stage = (id: string) => `file:///cache/wingdrop-outgoing/${id}/0/a.txt`;

	test("a send that ended well removes the copies made for it", async () => {
		await show();
		diskFiles.add(stage("s1")).add(stage("s2"));
		await act(async () => useWingdropStore.getState().trackSend("j", sentTo("Desk", { stage: "s1" })));
		expect(diskFiles.has(stage("s1"))).toBe(true);
		await emit({ JobCompleted: { ...job, job_id: "j", output: { type: "Success" } as JobOutput } });
		expect([...diskFiles]).toEqual([stage("s2")]);
	});

	test("a failed send shows its cause and keeps the copies, to send them again", async () => {
		jobsData.jobs = [sendJob("j")];
		await show();
		diskFiles.add(stage("s1")).add(stage("s2"));
		await act(async () => useWingdropStore.getState().trackSend("j", sentTo("Desk", { stage: "s1" })));
		await emit({ JobFailed: { ...job, job_id: "j", error: "Connection lost" } });
		expect(screen.text()).toContain("Could not send to Desk");
		expect(screen.text()).toContain("Connection lost");
		expect([...diskFiles]).toEqual([stage("s1"), stage("s2")]);
	});

	test("an end that came before the send action returned still counts", async () => {
		await show();
		await emit({ JobCompleted: { ...job, job_id: "j", output: { type: "Success" } as JobOutput } });
		await act(async () => useWingdropStore.getState().trackSend("j", sentTo("Desk")));
		expect(screen.text()).toContain("Delivered to Desk");
	});

	test("the job list ends a send whose event was lost", async () => {
		jobsData.jobs = [sendJob("j")];
		await show();
		await act(async () => useWingdropStore.getState().trackSend("j", sentTo("Desk")));
		expect(screen.text()).toBe("");
		jobsData.jobs = [sendJob("j", { status: "completed" })];
		await show();
		expect(screen.text()).toContain("Delivered to Desk");
	});

	test("a drop that ended or left the history refreshes it", async () => {
		await show();
		const refreshes = watchRefreshes();
		const reads = () =>
			refreshes.mock.calls.filter(([filters]) => filters?.queryKey?.[1] === "network.wingdrop.history").length;
		try {
			await emit({ WingdropSendUpdated: { drop: sentDrop("j", "failed", { cause: "unreachable" }) } });
			expect(reads()).toBe(1);
			await emit({ WingdropHistoryCleared: { drop_id: null } });
			expect(reads()).toBe(2);
		} finally {
			refreshes.mockRestore();
		}
	});

	test("ignores the end of other jobs", async () => {
		await show();
		await emit({ JobFailed: { job_type: "indexer", device_id: "phone", job_id: "x", error: "No" } });
		expect(useWingdropStore.getState().results).toEqual({});
	});

	test("copies of an earlier session go away, unless a send still reads them", async () => {
		diskFiles.add(stage("old"));
		jobsData.jobs = [sendJob("j")];
		await show();
		expect(diskFiles.size).toBe(1);
		await screen.unmount();

		jobsData.jobs = [];
		jobsData.error = new Error("Jobs unavailable");
		await show();
		expect(diskFiles.size).toBe(1);
		await screen.unmount();

		delete jobsData.error;
		await show();
		expect(diskFiles.size).toBe(0);
	});
});

describe("Wingdrop notifications", () => {
	test("announces an offer and its files outside the app, and nothing while it is open", async () => {
		await show();
		await show(drop("seen", "pending"));
		expect(nativeModule.showNotification).not.toHaveBeenCalled();
		await changeAppState("background");
		await show(drop("seen", "pending"), drop("a", "pending"));
		await show(drop("seen", "pending"), drop("a", "completed"));
		expect(nativeModule.showNotification.mock.calls.map(([alert]) => alert)).toEqual([
			{ id: "wingdrop:a", title: "Desk wants to send you files", body: "report.pdf", sound: true },
			{ id: "wingdrop:a", title: "Received 1 file from Desk", body: "report.pdf", sound: true },
		]);
	});

	test("follows the Wingdrop switches", async () => {
		const categories = { ...DEFAULT_NOTIFICATIONS.categories, wingdrop: { notify: false, sound: true } };
		queries.set("config.app.get", { data: { wingdrop: {}, notifications: { ...DEFAULT_NOTIFICATIONS, categories } } });
		await show();
		await changeAppState("background");
		await show(drop("a", "pending"));
		expect(nativeModule.showNotification).not.toHaveBeenCalled();
	});
});
