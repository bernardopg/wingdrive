import type { Device, NetworkStatus, PairedDeviceInfo, Volume, WingdropPeer } from "@wingdrive/ts-client";
import type { Severity } from "../../components/StatusIndicator";
import {
	sendFailure,
	type Message,
	type SendResult,
	type SentDrop,
} from "../../components/wingdrop/wingdropLogic";
import { formatBytes } from "../../utils/formatBytes";

/** Free space under this share of the disk is worth a warning. */
const LOW_SPACE_SHARE = 0.05;

/** A device of the person's, from the paired devices, the library, or both. */
export interface NetworkPeer {
	id: string;
	name: string;
	isCurrent: boolean;
	isPaired: boolean;
	isConnected: boolean;
	/** The paired-device record, with the versions read when it was paired */
	paired?: PairedDeviceInfo;
	/** The library record, with the hardware and the connection method */
	device?: Device;
	/** The Wingdrop switch of this peer; absent when it could not be read */
	wingdrop?: WingdropPeer;
}

export interface DeviceAlert extends Message {
	id: string;
	severity: Extract<Severity, "warning" | "error">;
	/** Text under the message, shown as it came from the core */
	detail?: string;
	/** The send this alert is about; it leaves when the person dismisses it */
	jobId?: string;
}

export interface StatusLabel extends Message {
	severity: Severity;
}

/**
 * Joins the lists that describe devices, sorted by name so rows keep their place between reads.
 *
 * Any list that says a device is connected is enough: each reads a different source, and one of them
 * can be empty for a moment between requests, which made the row blink.
 */
export function mergePeers(
	paired: readonly PairedDeviceInfo[] = [],
	devices: readonly Device[] = [],
	wingdrop: readonly WingdropPeer[] = [],
): NetworkPeer[] {
	const ids = new Set([...paired, ...devices].map(({ id }) => id));
	return [...ids]
		.map((id): NetworkPeer => {
			const pairing = paired.find((item) => item.id === id);
			const device = devices.find((item) => item.id === id);
			const trust = wingdrop.find((item) => item.device_id === id);
			return {
				id,
				name: pairing?.name ?? device?.name ?? id,
				isCurrent: device?.is_current ?? false,
				isPaired: !!pairing || !!device?.is_paired,
				isConnected: !!(pairing?.isConnected || device?.is_connected || trust?.is_connected),
				paired: pairing,
				device,
				wingdrop: trust,
			};
		})
		.sort((a, b) => a.name.localeCompare(b.name) || a.id.localeCompare(b.id));
}

function lowSpaceAlerts(volumes: readonly Volume[], deviceId: string): DeviceAlert[] {
	return volumes
		.filter(
			(volume) =>
				volume.device_id === deviceId &&
				volume.is_user_visible &&
				volume.volume_type === "Primary" &&
				volume.total_capacity > 0 &&
				volume.available_space / volume.total_capacity < LOW_SPACE_SHARE,
		)
		.map((volume) => ({
			id: `space:${volume.id}`,
			severity: "warning" as const,
			key: "Low storage: {{space}} free",
			values: { space: formatBytes(volume.available_space) },
		}));
}

/** The device answered that it has no record of the pairing, so nothing works until it is paired again. */
export function isForgotten(peer: Pick<NetworkPeer, "paired">): boolean {
	return peer.paired?.knownThere === false;
}

/** The last send to the device, when it ended badly. A later success clears it. */
function sendAlert(
	deviceId: string,
	sent: Readonly<Record<string, SentDrop>>,
	results: Readonly<Record<string, SendResult>>,
	dismissed: readonly string[],
): DeviceAlert | null {
	const last = Object.entries(sent)
		.filter(([jobId, drop]) => drop.deviceId === deviceId && results[jobId])
		.sort(([, a], [, b]) => b.startedAt - a.startedAt)[0];
	if (!last) return null;
	const [jobId] = last;
	const result = results[jobId];
	if (result.status !== "failed" || dismissed.includes(jobId)) return null;
	const reason = sendFailure(result);
	if (reason === "failed") {
		return { id: `send:${jobId}`, jobId, severity: "error", key: "The last send failed", detail: result.error };
	}
	if (reason === "unanswered") {
		return { id: `send:${jobId}`, jobId, severity: "warning", key: "The last offer was not answered in time" };
	}
	// Declining or cancelling is a choice of the other person, not a fault.
	return null;
}

export function peerAlerts(
	peer: Pick<NetworkPeer, "id" | "paired">,
	{
		volumes = [],
		sent,
		results,
		dismissed,
	}: {
		volumes?: readonly Volume[];
		sent: Readonly<Record<string, SentDrop>>;
		results: Readonly<Record<string, SendResult>>;
		dismissed: readonly string[];
	},
): DeviceAlert[] {
	const failure = sendAlert(peer.id, sent, results, dismissed);
	const pairing: DeviceAlert[] = isForgotten(peer)
		? [{ id: "pairing", severity: "error", key: "That device has no record of this pairing" }]
		: [];
	return [...pairing, ...(failure ? [failure] : []), ...lowSpaceAlerts(volumes, peer.id)];
}

/** What the phone itself needs to sync and receive files. */
export function phoneAlerts({
	deviceId,
	volumes = [],
	backgroundError,
	storageAccess,
}: {
	deviceId?: string;
	volumes?: readonly Volume[];
	/** Why background sync is not running although it is on; undefined when there is no problem */
	backgroundError?: string;
	storageAccess: boolean;
}): DeviceAlert[] {
	const alerts: DeviceAlert[] = [];
	if (backgroundError !== undefined) {
		alerts.push({
			id: "background",
			severity: "warning",
			key: "Background sync is not running",
			detail: backgroundError || undefined,
		});
	}
	if (!storageAccess) {
		alerts.push({ id: "storage-access", severity: "warning", key: "WingDrive cannot read the files on this device" });
	}
	return deviceId ? [...alerts, ...lowSpaceAlerts(volumes, deviceId)] : alerts;
}

/**
 * One state for the device. An error stays visible while the device is away, because it still needs
 * an answer; a warning does not, because being away explains more.
 */
export function peerStatus(
	peer: Pick<NetworkPeer, "isCurrent" | "isConnected">,
	alerts: readonly DeviceAlert[],
): StatusLabel {
	const error = alerts.find((alert) => alert.severity === "error");
	if (error) return { severity: "error", key: error.key, values: error.values };
	if (!peer.isCurrent && !peer.isConnected) return { severity: "offline", key: "Disconnected" };
	const warning = alerts[0];
	if (warning) return { severity: "warning", key: warning.key, values: warning.values };
	return { severity: "ok", key: peer.isCurrent ? "This device" : "Connected" };
}

/** State of this phone's networking, or null until it is known. */
export function networkStatus({
	status,
	failed,
	enabled,
}: {
	status: Pick<NetworkStatus, "running"> | undefined;
	/** The state could not be read at all */
	failed: boolean;
	/** The setting; undefined until it is read */
	enabled: boolean | undefined;
}): StatusLabel | null {
	if (status?.running) return { severity: "ok", key: "P2P enabled" };
	if (enabled === false) return { severity: "offline", key: "P2P disabled" };
	if (!status) return failed ? { severity: "error", key: "Could not read the network status" } : null;
	// Without the setting, "stopped" could be the person's own choice.
	return enabled ? { severity: "error", key: "P2P is on but not running. Restart the app." } : null;
}
