import type { ExtendedJobListItem, WingdropIncoming, WingdropOffer } from "@wingdrive/ts-client";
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
