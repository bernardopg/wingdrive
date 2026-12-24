import type {
	ExtendedJobListItem,
	WingdropHistoryEntry,
	WingdropIncoming,
	WingdropOffer,
	WingdropOutgoing,
} from "@wingdrive/ts-client";
import { SEND_JOB, type SentDrop } from "../components/wingdrop/wingdropLogic";

export function drop(
	id: string,
	state: WingdropIncoming["state"] = "pending",
	{ offer, ...fields }: Partial<Omit<WingdropIncoming, "offer">> & { offer?: Partial<WingdropOffer> } = {},
): WingdropIncoming {
	return {
		state,
		reason: null,
		destinations: [],
		received_files: 0,
		received_bytes: 0,
		...fields,
		offer: {
			id,
			from_device_id: "desk",
			from_device_name: "Desk",
			items: [{ name: "report.pdf", size: 2048, is_dir: false, file_count: 1 }],
			total_bytes: 2048,
			file_count: 1,
			expires_at: "2026-12-22T12:05:00Z",
			auto_accepted: false,
			...offer,
		},
	};
}

/** A drop this phone sends to Desk. */
export function sentDrop(
	id: string,
	state: WingdropOutgoing["state"] = "waiting",
	fields: Partial<WingdropOutgoing> = {},
): WingdropOutgoing {
	return {
		drop_id: `drop-${id}`,
		job_id: id,
		device_id: "desk",
		device_name: "Desk",
		state,
		cause: null,
		reason: null,
		file_count: 1,
		total_bytes: 100,
		sent_bytes: 0,
		expires_at: state === "waiting" ? "2026-12-22T12:05:00Z" : null,
		started_at: "2026-12-22T12:00:00Z",
		...fields,
	};
}

/** A drop between this phone and Desk that ended. */
export function endedDrop(id: string, fields: Partial<WingdropHistoryEntry> = {}): WingdropHistoryEntry {
	return {
		drop_id: id,
		direction: "sent",
		device_id: "desk",
		device_name: "Desk",
		result: "completed",
		cause: null,
		reason: null,
		items: [{ name: "trip", is_dir: true, file_count: 2, arrived_files: 2, path: "/data/trip", exists: true }],
		item_count: 2,
		file_count: 3,
		total_bytes: 2048,
		arrived_files: 3,
		arrived_bytes: 2048,
		started_at: "2026-12-24T10:00:00Z",
		ended_at: "2026-12-24T10:05:00Z",
		continues: null,
		can_retry: false,
		...fields,
	};
}

export function sendJob(id: string, fields: Partial<ExtendedJobListItem> = {}): ExtendedJobListItem {
	return {
		id,
		name: SEND_JOB,
		status: "running",
		progress: 0,
		device_id: "phone",
		action_type: null,
		action_context: null,
		created_at: "2026-12-22T12:00:00Z",
		started_at: "2026-12-22T12:00:00Z",
		completed_at: null,
		...fields,
	};
}

export function sentTo(name: string, fields: Partial<SentDrop> = {}): SentDrop {
	return { deviceId: name.toLowerCase(), deviceName: name, fileCount: 1, startedAt: 1, ...fields };
}
