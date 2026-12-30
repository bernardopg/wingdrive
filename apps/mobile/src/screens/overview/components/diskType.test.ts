import { describe, expect, test } from "bun:test";
import type { ClassSignal } from "@wingdrive/ts-client";
import en from "../../../i18n/locales/en/common.json";
import pt from "../../../i18n/locales/pt/common.json";
import { classSource, DISK_TYPE_LABELS, signalPhrase, volumeClass } from "./diskType";

const signals: ClassSignal[] = [
	{ type: "FileSystem", name: "ext4" },
	{ type: "NetworkMount", name: "cifs" },
	{ type: "BuiltInFlash" },
	{ type: "Transport", name: "NVMe" },
	{ type: "Controller", name: "SCSI" },
	{ type: "UsbBridge" },
	{ type: "VirtualDisk", name: "loop" },
	{ type: "NetworkDisk", name: "iSCSI" },
	{ type: "UnknownTransport" },
	{ type: "NonRotational" },
	{ type: "Rotational" },
	{ type: "SolidState" },
	{ type: "RotationRate", rpm: 5400 },
	{ type: "SilentDisk" },
	{ type: "SpansDisks" },
	{ type: "NoMetadata" },
	{ type: "Probe", read_us: 460, write_us: 9600, spread: false },
	{ type: "Probe", read_us: 14000, write_us: 9600, spread: true },
];

describe("the type of a disk on the phone", () => {
	test("the choice of the user wins over the suggestion", () => {
		expect(volumeClass({ user_class: "HDD", disk_type: "SSD" })).toBe("HDD");
		expect(volumeClass({ user_class: null, disk_type: "SSD" })).toBe("SSD");
		expect(volumeClass({})).toBe("Unknown");
		const evidence = { confidence: "Low", signals: [] } as const;
		expect(classSource({ user_class: "HDD", class_evidence: { ...evidence, signals: [] } })).toBe("Set by you");
		expect(classSource({ user_class: null, class_evidence: { ...evidence, signals: [] } })).toBe("Low confidence");
		expect(classSource({})).toBe("No confidence");
	});

	test("every signal has a sentence of its own in both languages, with its values", () => {
		const phrases = signals.map(signalPhrase);
		expect(new Set(phrases.map(({ key }) => key)).size).toBe(signals.length);
		for (const { key, values = {} } of phrases) {
			const used = [...key.matchAll(/{{(\w+)}}/g)].map(([, name]) => name).sort();
			expect(used).toEqual(Object.keys(values).sort());
			const translated = (pt as Record<string, string>)[key];
			expect((en as Record<string, string>)[key]).toBe(key);
			expect(translated).toBeTruthy();
			for (const name of used) expect(translated).toContain(`{{${name}}}`);
		}
		// SSD and HDD are the same in both languages.
		const words = Object.values(DISK_TYPE_LABELS).filter((label) => label !== label.toUpperCase());
		expect(words).toHaveLength(3);
		for (const label of words) expect(pt).toHaveProperty([label]);
	});

	test("a signal of a newer version does not break the list", () => {
		const later = { type: "Telepathy" } as unknown as ClassSignal;
		expect(signalPhrase(later).key).toBe("Another sign that this version does not know");
	});
});
