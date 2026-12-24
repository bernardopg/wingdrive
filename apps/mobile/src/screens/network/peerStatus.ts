import {
	deviceHealth,
	needsPairing,
	REASON_SEVERITY,
	type Device,
	type DeviceHealth,
	type DeviceHealthReason,
	type NetworkStatus,
	type PairedDeviceInfo,
	type Volume,
	type WingdropPeer,
} from "@wingdrive/ts-client";
import type { Severity } from "../../components/StatusIndicator";
import type { Message, SendResult, SentDrop } from "../../components/wingdrop/wingdropLogic";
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
	/** The library record, with the hardware */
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

const REASON_TEXT = {
	not_paired_there: "That device has no record of this pairing",
	identity_mismatch: "The saved pairing does not match that device",
	destination_not_writable: "That device cannot save files in its folder",
	unreachable: "Disconnected",
	incompatible_version: "The WingDrive versions do not work together",
	relay_only: "Connected through a relay, transfers can be slow",
	low_space: "Little space left for files on that device",
	last_drop_failed: "The last send failed",
} satisfies Record<DeviceHealthReason, string>;

/** Joins the lists that describe devices, sorted by name so rows keep their place between reads. */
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
				isConnected: pairing?.isConnected ?? device?.is_connected ?? false,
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

/** Nothing works with the device until it is paired again. */
export function mustPairAgain({ paired }: Pick<NetworkPeer, "paired">): boolean {
	return needsPairing(paired && deviceHealth(paired));
}

/** The last send to the device from this phone, when it did not arrive. */
function failedSend(
	deviceId: string,
	sent: Readonly<Record<string, SentDrop>>,
	results: Readonly<Record<string, SendResult>>,
): { jobId: string; detail?: string } | undefined {
	const last = Object.entries(sent)
		.filter(([jobId, drop]) => drop.deviceId === deviceId && results[jobId])
		.sort(([, a], [, b]) => b.startedAt - a.startedAt)[0];
	if (!last) return undefined;
	const [jobId] = last;
	const { status, error } = results[jobId];
	return status === "failed" ? { jobId, detail: error } : undefined;
}

/**
 * The state of another device and what needs attention on it. The core decides both; the phone adds
 * the error of its last send, and hides that failure once the person dismissed it.
 */
export function peerHealth(
	peer: Pick<NetworkPeer, "id" | "isConnected" | "paired">,
	{
		sent,
		results,
		dismissed,
	}: {
		sent: Readonly<Record<string, SentDrop>>;
		results: Readonly<Record<string, SendResult>>;
		dismissed: readonly string[];
	},
): { status: StatusLabel; alerts: DeviceAlert[] } {
	const health: DeviceHealth = deviceHealth(peer.paired ?? { isConnected: peer.isConnected });
	const failure = failedSend(peer.id, sent, results);
	const isSeen = !!failure && dismissed.includes(failure.jobId);
	const reasons = health.reasons.filter((reason) => reason !== "last_drop_failed" || !isSeen);
	const alerts = reasons.flatMap((reason): DeviceAlert[] => {
		const severity = REASON_SEVERITY[reason];
		// Being away is the state, and nothing to act on.
		if (severity === "offline") return [];
		return [{ id: reason, severity, key: REASON_TEXT[reason], ...(reason === "last_drop_failed" && failure) }];
	});
	// The failure is the least of the reasons, so without it nothing is left or nothing changes.
	const [first] = reasons;
	return {
		alerts,
		status: first ? { severity: health.severity, key: REASON_TEXT[first] } : { severity: "ok", key: "Connected" },
	};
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

/** One state for this phone: what needs attention first, if anything. */
export function phoneStatus(alerts: readonly DeviceAlert[]): StatusLabel {
	const [first] = alerts;
	return first
		? { severity: first.severity, key: first.key, values: first.values }
		: { severity: "ok", key: "This device" };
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
