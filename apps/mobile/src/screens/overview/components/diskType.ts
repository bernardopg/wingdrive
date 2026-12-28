// What the phone says about the medium of a disk. Kept free of React Native imports so bun can
// test it. The texts are English catalog keys, with the values that go into them.

import type { ClassConfidence, ClassSignal, DiskType, Volume } from "@wingdrive/ts-client";

/** A catalog key and its values. */
export interface Phrase {
	key: string;
	values?: Record<string, string | number>;
}

export const DISK_TYPE_LABELS: Record<DiskType, string> = {
	SSD: "SSD",
	HDD: "HDD",
	Network: "Network",
	Virtual: "Virtual",
	Unknown: "Unknown",
};

const CONFIDENCE_LABELS: Record<ClassConfidence, string> = {
	High: "High confidence",
	Medium: "Medium confidence",
	Low: "Low confidence",
	Unknown: "No confidence",
};

/** The choices that `volumes.set_class` takes. `null` gives the decision back to detection. */
export const DISK_TYPE_CHOICES = [null, "SSD", "HDD", "Network", "Virtual"] as const satisfies readonly (DiskType | null)[];

/** Medium of a volume: what the user chose, or else what detection suggests. */
export function volumeClass(volume: Pick<Volume, "user_class" | "disk_type">): DiskType {
	return volume.user_class ?? volume.disk_type ?? "Unknown";
}

/** Who says what the volume is: the user, or detection with its confidence. */
export function classSource(volume: Pick<Volume, "user_class" | "class_evidence">): string {
	return volume.user_class ? "Set by you" : CONFIDENCE_LABELS[volume.class_evidence?.confidence ?? "Unknown"];
}

/** One fact behind the suggestion, in the words that the desktop uses. */
export function signalPhrase(signal: ClassSignal): Phrase {
	switch (signal.type) {
		case "FileSystem":
			return { key: "Filesystem: {{name}}", values: { name: signal.name } };
		case "NetworkMount":
			return { key: "Network folder ({{name}}): the server does not name its disk", values: { name: signal.name } };
		case "BuiltInFlash":
			return { key: "Built-in storage, which is always flash" };
		case "Transport":
			return { key: "Connected by {{name}}", values: { name: signal.name } };
		case "Controller":
			return { key: "Connected by {{name}}: a controller can answer for the disk", values: { name: signal.name } };
		case "UsbBridge":
			return { key: "Connected by USB: the adapter can hide the disk" };
		case "VirtualDisk":
			return { key: "Virtual disk ({{name}}): the real disk is hidden", values: { name: signal.name } };
		case "NetworkDisk":
			return { key: "Network disk ({{name}}): the server does not name its disk", values: { name: signal.name } };
		case "UnknownTransport":
			return { key: "The system does not say how the disk is connected" };
		case "NonRotational":
			return { key: "The system says that the disk has no moving parts" };
		case "Rotational":
			return { key: "The system says that the disk spins" };
		case "SolidState":
			return { key: "The disk reports that it has no moving parts" };
		case "RotationRate":
			return { key: "The disk reports {{rpm}} rpm", values: { rpm: signal.rpm } };
		case "SilentDisk":
			return { key: "The disk does not report a rotation speed" };
		case "SpansDisks":
			return { key: "The volume uses several disks" };
		case "NoMetadata":
			return { key: "The system reports nothing about the disk" };
		case "Probe": {
			const values = { read_us: signal.read_us, write_us: signal.write_us };
			return signal.spread
				? { key: "Measured: {{read_us}} µs for a random read all over the disk, {{write_us}} µs for a flushed write", values }
				: { key: "Measured: {{read_us}} µs for a random read in a new file, {{write_us}} µs for a flushed write", values };
		}
		default:
			// A paired device with a newer version can send a signal that this one does not know.
			return { key: "Another sign that this version does not know" };
	}
}
