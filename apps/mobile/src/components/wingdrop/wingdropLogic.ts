import type {
	ExtendedJobListItem,
	WingdropCause,
	WingdropHistoryEntry,
	WingdropIncoming,
	WingdropOutgoing,
	WingdropOutgoingState,
} from "@wingdrive/ts-client";
import type { Severity } from "../StatusIndicator";

export function lastSegment(path: string): string {
	return path.split(/[\\/]/).filter(Boolean).at(-1) ?? path;
}

/** Job that sends a drop to a paired device. */
export const SEND_JOB = "wingdrop_send";

/** How often received drops are read: fast while files arrive, slow as a net for lost events. */
export const RECEIVING_POLL_MS = 1000;
export const IDLE_POLL_MS = 15_000;

/** Ended transfers kept on screen, for each direction. */
const RECENT_LIMIT = 3;

/** A catalog key with its values, so the text is translated where it is rendered. */
export interface Message {
	key: string;
	values?: Record<string, string | number>;
}

/** A reason in the words of the core. The one that names a file has to be taken apart to translate it. */
export function reasonMessage(reason: string): Message {
	const name = /^Sending (.+) failed$/s.exec(reason)?.[1];
	return name ? { key: "Sending {{name}} failed", values: { name } } : { key: reason };
}

export function incomingPollInterval(drops: readonly WingdropIncoming[] | undefined): number {
	return drops?.some((drop) => drop.state === "receiving") ? RECEIVING_POLL_MS : IDLE_POLL_MS;
}

/** The oldest offer that still needs an answer and was not put aside. */
export function offerToPrompt(
	drops: readonly WingdropIncoming[] | undefined,
	snoozed: readonly string[],
): WingdropIncoming | undefined {
	return drops
		?.filter((drop) => drop.state === "pending" && !drop.offer.auto_accepted && !snoozed.includes(drop.offer.id))
		.sort((a, b) => Date.parse(a.offer.expires_at) - Date.parse(b.offer.expires_at))[0];
}

/** "1 file" and "n files" are separate keys: Hermes has no plural rules to rely on. */
export function filesMessage(count: number): Message {
	return count === 1 ? { key: "1 file" } : { key: "{{count}} files", values: { count } };
}

export type SendFailure = "declined" | "unanswered" | "cancelled" | "failed";

/** Why a send ended. A refusal is the other person's answer, not a fault to fix. */
export function sendFailure({ outcome, cause, error }: Pick<SendResult, "outcome" | "cause" | "error">): SendFailure {
	if (outcome === "declined") return "declined";
	if (cause) return cause === "no_answer" ? "unanswered" : cause === "receiver_cancelled" ? "cancelled" : "failed";
	// Only the text of the job is left when the typed result was missed.
	if (!error) return "failed";
	if (/declined the files/i.test(error)) return "declined";
	if (/did not answer in time/i.test(error)) return "unanswered";
	if (/cancelled the drop|cancelled by the receiving device/i.test(error)) return "cancelled";
	return "failed";
}

/** What to do about a fault, for the causes that have an answer. */
const CAUSE_MESSAGES: Partial<Record<WingdropCause, string>> = {
	unreachable: "Could not reach {{name}}",
	networking_off: "Networking is off on this phone",
	not_paired: "{{name}} no longer has this phone paired",
	turned_off: "{{name}} is not receiving files",
	not_writable: "{{name}} cannot save files in its folder",
	no_space: "{{name}} does not have enough free space for these files",
	incomplete: "Not every file reached {{name}}",
	unconfirmed: "The files were sent, but {{name}} did not confirm them",
	source_changed: "The files changed while the transfer was paused. Send them again.",
	interrupted: "WingDrive closed before the files were sent",
};

/** The result of a drop the core tracks, or undefined while it runs. */
export function outgoingResult(drop: WingdropOutgoing | undefined): SendResult | undefined {
	if (!drop) return undefined;
	const { state, cause, reason } = drop;
	switch (state) {
		case "offering":
		case "waiting":
		case "sending":
		case "paused":
			return undefined;
		case "completed":
			return { status: "completed", outcome: state };
		case "cancelled":
			if (cause !== "receiver_cancelled") return { status: "cancelled", outcome: state };
	}
	return { status: "failed", outcome: state, cause: cause ?? undefined, error: reason ?? undefined };
}

export interface SentDrop {
	deviceId: string;
	deviceName: string;
	fileCount: number;
	/** Folder with the copies of the picked files, removed when the send ends */
	stage?: string;
	startedAt: number;
}

export interface SendResult {
	status: "completed" | "failed" | "cancelled";
	/** Missing when only the job told how it ended */
	outcome?: WingdropOutgoingState;
	cause?: WingdropCause;
	error?: string;
}

export interface Transfer {
	id: string;
	direction: "in" | "out";
	/** Unknown for a send that started before this session */
	deviceId?: string;
	title: Message;
	detail: Message | null;
	severity: Severity | null;
	active: boolean;
	/** An offer put aside that still waits for an answer */
	pending: boolean;
	/** From 0 to 1, or null when there is nothing to measure yet */
	fraction: number | null;
	/** When the wait for an answer ends */
	expiresAt?: string | null;
	bytes: { done: number; total: number } | null;
	/** Where received items are on this phone */
	paths: string[];
}

function incomingTransfer(drop: WingdropIncoming): Transfer {
	const { offer, state } = drop;
	const name = offer.from_device_name;
	const receiving = state === "receiving" || state === "paused";
	const details: Record<WingdropIncoming["state"], Message | null> = {
		pending: { key: "Waiting for your answer" },
		receiving: null,
		paused: { key: "Paused until {{name}} is back", values: { name } },
		completed: { key: "Received" },
		declined: { key: "Declined" },
		expired: { key: "The offer expired" },
		cancelled: drop.reason ? reasonMessage(drop.reason) : { key: "Cancelled" },
	};
	return {
		id: offer.id,
		direction: "in",
		deviceId: offer.from_device_id,
		title: { key: "From {{name}}", values: { name } },
		detail: details[state],
		severity: state === "completed" ? "ok" : state === "cancelled" || state === "expired" ? "warning" : null,
		active: receiving,
		pending: state === "pending",
		expiresAt: state === "pending" ? offer.expires_at : null,
		fraction: receiving && offer.total_bytes > 0 ? Math.min(1, drop.received_bytes / offer.total_bytes) : null,
		bytes: receiving && offer.total_bytes > 0 ? { done: drop.received_bytes, total: offer.total_bytes } : null,
		paths: state === "completed" ? drop.destinations : [],
	};
}

/** The result of a send, from its event or, when that was missed, from the job list. */
export function sendResult(
	job: Pick<ExtendedJobListItem, "status"> | undefined,
	result: SendResult | undefined,
): SendResult | undefined {
	if (result) return result;
	if (job?.status === "completed" || job?.status === "failed" || job?.status === "cancelled") {
		return { status: job.status };
	}
	return undefined;
}

function failureDetail(name: string, result: SendResult): { detail: Message; severity: Severity | null } {
	const known = result.cause && CAUSE_MESSAGES[result.cause];
	switch (sendFailure(result)) {
		case "declined":
			return { detail: { key: "{{name}} declined the files", values: { name } }, severity: null };
		case "cancelled":
			return { detail: { key: "{{name}} cancelled the transfer", values: { name } }, severity: "warning" };
		case "unanswered":
			return { detail: { key: "{{name}} did not answer in time", values: { name } }, severity: "warning" };
		default:
			return {
				detail: known ? { key: known, values: { name } } : { key: result.error || "The files were not delivered" },
				severity: "error",
			};
	}
}

function outgoingTransfer(
	id: string,
	job: ExtendedJobListItem | undefined,
	sent: SentDrop | undefined,
	result: SendResult | undefined,
	drop: WingdropOutgoing | undefined,
): Transfer {
	const ended = outgoingResult(drop) ?? (drop ? undefined : sendResult(job, result));
	const name = drop?.device_name ?? sent?.deviceName;
	const base = {
		id,
		direction: "out" as const,
		deviceId: drop?.device_id ?? sent?.deviceId,
		title: name !== undefined
			? { key: "To {{name}}", values: { name } }
			: { key: "Sending with Wingdrop" },
		pending: false,
		paths: [],
	};
	if (ended) {
		const outcome =
			ended.status === "completed"
				? { detail: { key: "Delivered" }, severity: "ok" as const }
				: ended.status === "cancelled"
					? { detail: { key: "Cancelled" }, severity: null }
					: failureDetail(name ?? "", ended);
		return { ...base, ...outcome, active: false, fraction: null, bytes: null };
	}
	if (drop) {
		const { state, sent_bytes: done, total_bytes: total } = drop;
		const paused = state === "paused";
		const sending = state === "sending" || paused;
		return {
			...base,
			detail: paused
				? { key: "Paused until {{name}} is back", values: { name: drop.device_name } }
				: sending
				? null
				: state === "waiting"
					? { key: "Waiting for {{name}} to accept", values: { name: drop.device_name } }
					: { key: "Reaching {{name}}…", values: { name: drop.device_name } },
			severity: null,
			active: true,
			expiresAt: state === "waiting" ? drop.expires_at : null,
			fraction: sending && total > 0 ? Math.min(1, done / total) : null,
			bytes: sending && total > 0 ? { done, total } : null,
		};
	}
	const progress = job?.generic_progress;
	const sending = progress?.phase === "Sending";
	const { bytes_completed: done, total_bytes: total } = progress?.completion ?? {};
	return {
		...base,
		detail: sending
			? null
			: sent
				? { key: "Waiting for {{name}} to accept", values: { name: sent.deviceName } }
				: { key: progress?.message || "Sending…" },
		severity: null,
		active: true,
		fraction: sending ? (progress.percentage ?? 0) : null,
		bytes: sending && done != null && total ? { done, total } : null,
	};
}

/**
 * Every drop to show, running ones first. What the core says about a send wins over what this
 * session remembers, so a send reads the same after the app restarts.
 */
export function transfers({
	drops = [],
	outgoing = [],
	jobs,
	sent,
	results,
	deviceId,
}: {
	drops?: readonly WingdropIncoming[];
	outgoing?: readonly WingdropOutgoing[];
	jobs: readonly ExtendedJobListItem[];
	sent: Readonly<Record<string, SentDrop>>;
	results: Readonly<Record<string, SendResult>>;
	/** Only the drops exchanged with this device */
	deviceId?: string;
}): Transfer[] {
	const sendJobs = new Map(jobs.filter((job) => job.name === SEND_JOB).map((job) => [job.id, job]));
	const tracked = new Map(outgoing.map((drop) => [drop.job_id, drop]));
	const sends = [...new Set([...tracked.keys(), ...Object.keys(sent), ...sendJobs.keys()])]
		.map((id) => ({
			startedAt: sent[id]?.startedAt ?? Date.parse(tracked.get(id)?.started_at ?? sendJobs.get(id)?.created_at ?? ""),
			transfer: outgoingTransfer(id, sendJobs.get(id), sent[id], results[id], tracked.get(id)),
		}))
		.filter(({ transfer }) => transfer.active || transfer.deviceId)
		.sort((a, b) => b.startedAt - a.startedAt)
		.map(({ transfer }) => transfer);
	const all = [...drops.map(incomingTransfer), ...sends].filter(
		(transfer) => !deviceId || transfer.deviceId === deviceId,
	);
	const open = (transfer: Transfer) => transfer.active || transfer.pending;
	const recent = (direction: Transfer["direction"]) =>
		all.filter((transfer) => !open(transfer) && transfer.direction === direction).slice(0, RECENT_LIMIT);
	return [...all.filter(open), ...recent("in"), ...recent("out")];
}

export interface Notice extends Message {
	id: string;
	severity: Severity;
	/** Text under the message that is shown as it came from the core */
	detail?: Message;
}

/**
 * What changed between two reads of the received drops. Comparing states also catches changes whose
 * events were sent while the app was suspended. The first read reports nothing: it is history.
 */
export function incomingNotices(
	previous: readonly WingdropIncoming[] | undefined,
	next: readonly WingdropIncoming[],
): Notice[] {
	if (!previous) return [];
	const before = new Map(previous.map((drop) => [drop.offer.id, drop.state]));
	const notices: Notice[] = [];
	for (const { offer, state, reason } of next) {
		if (before.get(offer.id) === state) continue;
		const name = offer.from_device_name;
		const single = offer.file_count === 1;
		const values = { name, count: offer.file_count };
		const id = `${offer.id}:${state}`;
		if (state === "receiving" && offer.auto_accepted) {
			notices.push({
				id,
				severity: "ok",
				key: single ? "Receiving 1 file from {{name}}" : "Receiving {{count}} files from {{name}}",
				values,
			});
		} else if (state === "completed") {
			notices.push({
				id,
				severity: "ok",
				key: single ? "Received 1 file from {{name}}" : "Received {{count}} files from {{name}}",
				values,
			});
		} else if (state === "expired") {
			notices.push({ id, severity: "warning", key: "The offer from {{name}} expired", values });
		} else if (state === "cancelled") {
			notices.push({
				id,
				severity: "warning",
				key: "The transfer from {{name}} was cancelled",
				values,
				detail: reason ? reasonMessage(reason) : undefined,
			});
		}
	}
	return notices;
}

/** A message for the system's notifications; the body is plain text. */
export interface Alert extends Message {
	id: string;
	body: string;
}

/**
 * What to announce outside the app after a read of the received drops: offers that need an answer
 * and files that arrived. Both share the drop's id, so the second replaces the first.
 */
export function incomingAlerts(
	previous: readonly WingdropIncoming[] | undefined,
	next: readonly WingdropIncoming[],
): Alert[] {
	const before = new Map(previous?.map((drop) => [drop.offer.id, drop.state]));
	const received = new Map(incomingNotices(previous, next).map((notice) => [notice.id, notice]));
	const alerts: Alert[] = [];
	for (const { offer, state } of next) {
		const base = { id: `wingdrop:${offer.id}`, body: offer.items.map((item) => item.name).join(", ") };
		// The first read counts for offers: one may have started the app's process.
		if (state === "pending" && !offer.auto_accepted && !before.has(offer.id)) {
			alerts.push({
				...base,
				key: "{{name}} wants to send you files",
				values: { name: offer.from_device_name },
			});
		} else if (state === "completed") {
			const notice = received.get(`${offer.id}:completed`);
			if (notice) alerts.push({ ...base, key: notice.key, values: notice.values });
		}
	}
	return alerts;
}

export function sendNotice(jobId: string, drop: SentDrop, result: SendResult): Notice | null {
	const id = `${jobId}:${result.status}`;
	const name = drop.deviceName;
	if (result.status === "cancelled") return null;
	if (result.status === "completed") {
		return {
			id,
			severity: "ok",
			key: drop.fileCount === 1 ? "Delivered to {{name}}" : "Delivered {{count}} items to {{name}}",
			values: { name, count: drop.fileCount },
		};
	}
	const { detail, severity } = failureDetail(name, result);
	if (sendFailure(result) !== "failed" || (result.cause && CAUSE_MESSAGES[result.cause])) return { id, severity: severity ?? "warning", ...detail };
	return { id, severity: "error", key: "Could not send to {{name}}", values: { name }, detail: result.error ? { key: result.error } : undefined };
}

/** How a drop of the history ended. */
export function historyEnd(entry: WingdropHistoryEntry): { detail: Message; severity: Severity | null } {
	const { device_name: name, result, cause, reason } = entry;
	if (entry.direction === "sent") {
		if (result === "completed") return { detail: { key: "Delivered" }, severity: "ok" };
		if (result === "cancelled" && cause !== "receiver_cancelled") return { detail: { key: "Cancelled" }, severity: null };
		return failureDetail(name, {
			status: "failed",
			outcome: result,
			cause: cause ?? undefined,
			error: reason ?? undefined,
		});
	}
	switch (result) {
		case "completed":
			return { detail: { key: "Received" }, severity: "ok" };
		case "declined":
			return { detail: { key: "Declined" }, severity: null };
		case "expired":
			return { detail: { key: "The offer expired" }, severity: "warning" };
		case "cancelled":
			return { detail: { key: "Cancelled" }, severity: null };
		case "failed":
			return {
				detail:
					cause === "interrupted"
						? { key: "WingDrive closed before the transfer ended" }
						: reasonMessage(reason || "Not every file arrived"),
				severity: "error",
			};
	}
}
