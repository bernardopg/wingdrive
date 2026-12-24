import type { DeviceHealth, DeviceHealthReason, DeviceSeverity, PairedDeviceInfo } from "./generated/types";

/**
 * How much each reason weighs, to color a list of them. The state of the device itself is
 * `health.severity`: the core decides it.
 */
export const REASON_SEVERITY = {
	not_paired_there: "error",
	identity_mismatch: "error",
	destination_not_writable: "error",
	unreachable: "offline",
	incompatible_version: "warning",
	relay_only: "warning",
	low_space: "warning",
	last_drop_failed: "warning",
} as const satisfies Record<DeviceHealthReason, DeviceSeverity>;

/** The state of a paired device. A core older than 3.18 sends none, only whether the device is connected. */
export function deviceHealth(device: Pick<PairedDeviceInfo, "health" | "isConnected">): DeviceHealth {
	if (device.health) return device.health;
	return device.isConnected ? { severity: "ok", reasons: [] } : { severity: "offline", reasons: ["unreachable"] };
}

/** Nothing works with the device until it is paired again. */
export function needsPairing(health: DeviceHealth | undefined): boolean {
	return !!health?.reasons.some((reason) => reason === "not_paired_there" || reason === "identity_mismatch");
}
