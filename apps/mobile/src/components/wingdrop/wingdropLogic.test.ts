import { describe, expect, test } from "bun:test";
import type { GenericProgress, WingdropHistoryEntry } from "@wingdrive/ts-client";
import { drop, endedDrop, sendJob, sentDrop, sentTo } from "../../__fixtures__/wingdrop";
import {
	historyEnd,
	IDLE_POLL_MS,
	RECEIVING_POLL_MS,
	incomingNotices,
	incomingPollInterval,
	offerToPrompt,
	outgoingResult,
	sendFailure,
	sendNotice,
	transfers,
} from "./wingdropLogic";

const none = { jobs: [], sent: {}, results: {} };

function sending(percentage: number, bytes_completed: number, total_bytes: number): GenericProgress {
	return {
		percentage,
		phase: "Sending",
		current_path: null,
		message: "",
		completion: { completed: 0, total: 2, bytes_completed, total_bytes },
		performance: { rate: null, estimated_remaining: null, elapsed: null, error_count: 0, warning_count: 0 },
	};
}

describe("received offers", () => {
	test("reads fast only while files arrive", () => {
		expect(incomingPollInterval(undefined)).toBe(IDLE_POLL_MS);
		expect(incomingPollInterval([drop("a"), drop("b", "completed")])).toBe(IDLE_POLL_MS);
		expect(incomingPollInterval([drop("a"), drop("b", "receiving")])).toBe(RECEIVING_POLL_MS);
	});

	test("asks about the offer that expires first, never about accepted or postponed ones", () => {
		const later = drop("later", "pending", { offer: { expires_at: "2026-12-22T12:09:00Z" } });
		const sooner = drop("sooner", "pending", { offer: { expires_at: "2026-12-22T12:01:00Z" } });
		const automatic = drop("auto", "pending", { offer: { auto_accepted: true, expires_at: "2026-12-22T12:00:00Z" } });
		const drops = [automatic, later, sooner, drop("done", "completed")];
		expect(offerToPrompt(drops, [])?.offer.id).toBe("sooner");
		expect(offerToPrompt(drops, ["sooner"])?.offer.id).toBe("later");
		expect(offerToPrompt(drops, ["sooner", "later"])).toBeUndefined();
		expect(offerToPrompt(undefined, [])).toBeUndefined();
	});

	test("reports only what changed since the last read, including changes with no event", () => {
		expect(incomingNotices(undefined, [drop("old", "completed")])).toEqual([]);
		expect(incomingNotices([drop("a", "completed")], [drop("a", "completed")])).toEqual([]);
		const changed = incomingNotices(
			[drop("a", "receiving"), drop("b"), drop("c", "receiving")],
			[
				drop("a", "completed", { offer: { file_count: 3 } }),
				drop("b", "expired"),
				drop("c", "cancelled", { reason: "Cancelled by the sending device" }),
				drop("d", "receiving", { offer: { auto_accepted: true } }),
				drop("e", "declined"),
			],
		);
		expect(changed.map(({ severity, key, detail }) => ({ severity, key, detail }))).toEqual([
			{ severity: "ok", key: "Received {{count}} files from {{name}}", detail: undefined },
			{ severity: "warning", key: "The offer from {{name}} expired", detail: undefined },
			{ severity: "warning", key: "The transfer from {{name}} was cancelled", detail: { key: "Cancelled by the sending device" } },
			{ severity: "ok", key: "Receiving 1 file from {{name}}", detail: undefined },
		]);
	});
});

describe("sends", () => {
	test("tells the other person's answer from a fault, with the texts of the core", () => {
		expect(sendFailure({ error: "Desk declined the files" })).toBe("declined");
		expect(sendFailure({ error: "Desk did not answer in time" })).toBe("unanswered");
		expect(sendFailure({ error: "Desk cancelled the drop" })).toBe("cancelled");
		expect(sendFailure({ error: "Cancelled by the receiving device" })).toBe("cancelled");
		expect(sendFailure({ error: "Sending /a.txt failed: connection lost" })).toBe("failed");
		expect(sendFailure({})).toBe("failed");
	});

	test("only a fault is reported as an error, with its cause", () => {
		const desk = sentTo("Desk", { fileCount: 2 });
		expect(sendNotice("j", desk, { status: "completed" })).toMatchObject({ severity: "ok", values: { count: 2 } });
		expect(sendNotice("j", desk, { status: "cancelled" })).toBeNull();
		expect(sendNotice("j", desk, { status: "failed", error: "Desk declined the files" }))
			.toMatchObject({ severity: "warning", key: "{{name}} declined the files" });
		expect(sendNotice("j", desk, { status: "failed", error: "Disk error" }))
			.toMatchObject({ severity: "error", key: "Could not send to {{name}}", detail: { key: "Disk error" } });
	});
});

describe("sends the core tracks", () => {
	test("end in a result with its cause, and in none while they run", () => {
		expect(outgoingResult(undefined)).toBeUndefined();
		for (const state of ["offering", "waiting", "sending", "paused"] as const) {
			expect(outgoingResult(sentDrop("j", state))).toBeUndefined();
		}
		expect(outgoingResult(sentDrop("j", "completed"))?.status).toBe("completed");
		expect(outgoingResult(sentDrop("j", "cancelled", { cause: "sender_cancelled" }))?.status).toBe("cancelled");
		const failure = (state: "declined" | "expired" | "cancelled" | "failed", cause: Parameters<typeof sendFailure>[0]["cause"]) =>
			sendFailure(outgoingResult(sentDrop("j", state, { cause }))!);
		expect(failure("declined", undefined)).toBe("declined");
		expect(failure("expired", "no_answer")).toBe("unanswered");
		expect(failure("cancelled", "receiver_cancelled")).toBe("cancelled");
		expect(failure("failed", "unreachable")).toBe("failed");
	});

	test("say what to do about a known cause", () => {
		const changed = outgoingResult(sentDrop("j", "failed", { cause: "source_changed", reason: "a.pdf changed" }))!;
		expect(sendNotice("j", sentTo("Desk"), changed)).toMatchObject({
			key: "The files changed while the transfer was paused. Send them again.",
		});
		const full = outgoingResult(sentDrop("j", "failed", { cause: "no_space", reason: "This device does not have enough free space" }))!;
		expect(sendNotice("j", sentTo("Desk"), full)).toMatchObject({
			key: "{{name}} does not have enough free space for these files",
		});
		const notice = sendNotice("j", sentTo("Desk"), outgoingResult(sentDrop("j", "failed", { cause: "not_paired", reason: "Unknown device" }))!);
		expect(notice).toMatchObject({ severity: "error", key: "{{name}} no longer has this phone paired" });
	});

	test("need nothing this session remembers", () => {
		const row = (drop: ReturnType<typeof sentDrop>) => transfers({ ...none, outgoing: [drop] })[0];
		expect(row(sentDrop("j"))).toMatchObject({
			title: { values: { name: "Desk" } },
			active: true,
			fraction: null,
			expiresAt: "2026-12-22T12:05:00Z",
			detail: { key: "Waiting for {{name}} to accept" },
		});
		expect(row(sentDrop("j", "offering"))).toMatchObject({ fraction: null, detail: { key: "Reaching {{name}}…" } });
		expect(row(sentDrop("j", "sending", { sent_bytes: 40 }))).toMatchObject({ fraction: 0.4, bytes: { done: 40, total: 100 } });
		expect(row(sentDrop("j", "paused", { sent_bytes: 40 }))).toMatchObject({
			active: true,
			expiresAt: null,
			fraction: 0.4,
			bytes: { done: 40, total: 100 },
			detail: { key: "Paused until {{name}} is back", values: { name: "Desk" } },
		});
		expect(row(sentDrop("j", "declined"))).toMatchObject({ active: false, detail: { key: "{{name}} declined the files" } });
		// The job of a tracked drop never makes a second row.
		expect(transfers({ ...none, jobs: [sendJob("j")], sent: { j: sentTo("Desk") }, outgoing: [sentDrop("j")] })).toHaveLength(1);
	});
});

test("the history says how a drop ended, seen from this phone", () => {
	const end = (fields: Partial<WingdropHistoryEntry>) => {
		const { detail, severity } = historyEnd(endedDrop("a", fields));
		return [detail.key, severity];
	};
	expect(end({})).toEqual(["Delivered", "ok"]);
	expect(end({ result: "cancelled", cause: "sender_cancelled" })).toEqual(["Cancelled", null]);
	expect(end({ result: "cancelled", cause: "receiver_cancelled" })).toEqual(["{{name}} cancelled the transfer", "warning"]);
	expect(end({ result: "declined" })).toEqual(["{{name}} declined the files", null]);
	expect(end({ result: "expired", cause: "no_answer" })).toEqual(["{{name}} did not answer in time", "warning"]);
	expect(end({ result: "failed", cause: "interrupted" })).toEqual(["WingDrive closed before the files were sent", "error"]);
	const received = (fields: Partial<WingdropHistoryEntry>) => end({ direction: "received", ...fields });
	expect(received({})).toEqual(["Received", "ok"]);
	expect(received({ result: "declined" })).toEqual(["Declined", null]);
	expect(received({ result: "expired" })).toEqual(["The offer expired", "warning"]);
	expect(received({ result: "cancelled", cause: "sender_cancelled" })).toEqual(["Cancelled", null]);
	expect(received({ result: "failed", cause: "unreachable", reason: "The sending device stopped responding" })).toEqual([
		"The sending device stopped responding", "error",
	]);
	expect(received({ result: "failed" })).toEqual(["Not every file arrived", "error"]);
	expect(historyEnd(endedDrop("a", { direction: "received", result: "failed", reason: "Sending a b.txt failed" })).detail)
		.toEqual({ key: "Sending {{name}} failed", values: { name: "a b.txt" } });
});

describe("transfer rows", () => {
	test("measures a received drop by its bytes and offers its files when it ends", () => {
		const [receiving, done] = transfers({
			...none,
			drops: [
				drop("a", "receiving", { received_bytes: 512 }),
				drop("b", "completed", { destinations: ["/data/Wingdrop/report.pdf"] }),
			],
		});
		expect(receiving).toMatchObject({ active: true, fraction: 0.25, bytes: { done: 512, total: 2048 }, paths: [] });
		const [paused] = transfers({ ...none, drops: [drop("p", "paused", { received_bytes: 512 })] });
		expect(paused).toMatchObject({ active: true, fraction: 0.25, detail: { key: "Paused until {{name}} is back" } });
		expect(done).toMatchObject({ active: false, severity: "ok", fraction: null, paths: ["/data/Wingdrop/report.pdf"] });
	});

	test("shows no measure while the other device has not accepted, then the job's fraction", () => {
		const row = (fields: Parameters<typeof sendJob>[1]) =>
			transfers({ ...none, jobs: [sendJob("j", fields)], sent: { j: sentTo("Desk") } })[0];
		expect(row({})).toMatchObject({
			active: true, fraction: null, detail: { key: "Waiting for {{name}} to accept" },
		});
		expect(row({ generic_progress: sending(0, 0, 0) }))
			.toMatchObject({ fraction: 0, bytes: null, detail: null });
		expect(row({ generic_progress: sending(0.4, 40, 100) }))
			.toMatchObject({ fraction: 0.4, bytes: { done: 40, total: 100 }, detail: null });
	});

	test("keeps the reason of a failed send and shows sends of an earlier session only while they run", () => {
		const failed = transfers({
			...none,
			jobs: [sendJob("j", { status: "failed" })],
			sent: { j: sentTo("Desk") },
			results: { j: { status: "failed", error: "Disk error" } },
		});
		expect(failed).toMatchObject([{ severity: "error", detail: { key: "Disk error" } }]);
		expect(transfers({ ...none, jobs: [sendJob("old", { status: "completed" })] })).toEqual([]);
		expect(transfers({ ...none, jobs: [sendJob("old")] })).toHaveLength(1);
		expect(transfers({ ...none, jobs: [sendJob("copy", { name: "file_copy" })] })).toEqual([]);
	});

	test("filters by device, puts open drops first and keeps three ended ones each way", () => {
		const drops = [1, 2, 3, 4, 5].map((n) => drop(`in${n}`, "completed"));
		const all = transfers({
			drops: [...drops, drop("open", "receiving"), drop("other", "receiving", { offer: { from_device_id: "nas" } })],
			jobs: [],
			sent: { out: sentTo("Desk") },
			results: { out: { status: "completed" } },
			deviceId: "desk",
		});
		expect(all.map(({ id }) => id)).toEqual(["open", "in1", "in2", "in3", "out"]);
	});
});
