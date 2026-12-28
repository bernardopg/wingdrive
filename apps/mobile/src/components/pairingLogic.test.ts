import { describe, expect, test } from "bun:test";
import i18next from "i18next";
import pt from "../i18n/locales/pt/common.json";
import { describePairingProblem, joinSessionState, manualPairingInput, scannedPairingInput } from "./pairingLogic";

describe("pairing input", () => {
	test("ignores blank manual codes and trims the optional relay node ID", () => {
		expect(manualPairingInput("  ", "relay")).toBeNull();
		expect(manualPairingInput("word-code", "  relay  ")).toEqual({
			code: "word-code",
			node_id: "relay",
		});
		expect(manualPairingInput("word-code", "  ")).toEqual({ code: "word-code", node_id: null });
	});

	test("keeps the full QR payload for a cross-network join", () => {
		const data = '{"version":1,"words":"brave-lion","node_id":"relay-node","relay_url":"https://relay.example","session_id":"pair-1"}';
		expect(scannedPairingInput(data)).toEqual({
			words: "brave-lion",
			input: { code: data, node_id: "relay-node" },
		});
	});

	test("accepts legacy code fields and local word scans", () => {
		const legacy = '{"code":"brave lion"}';
		expect(scannedPairingInput(legacy)).toEqual({
			words: "brave lion",
			input: { code: legacy, node_id: null },
		});
		expect(scannedPairingInput("brave-lion")).toEqual({
			words: "brave-lion",
			input: { code: "brave-lion", node_id: null },
		});
	});

	test("leaves the scanner open for blank or unrecognized JSON payloads", () => {
		for (const data of ["", "   ", "null", "[]", "123", "{}", '{"words":["brave","lion"]}']) {
			expect(scannedPairingInput(data)).toBeNull();
		}
	});
});

describe("join session state", () => {
	test("keeps the session active until it finishes and exposes failures for a retry", () => {
		expect(joinSessionState(undefined)).toEqual({ failure: null, state: undefined });
		expect(joinSessionState("Authenticating")).toEqual({ failure: null, state: "Authenticating" });
		expect(joinSessionState("Completed")).toEqual({ failure: null, state: "Completed" });
		expect(joinSessionState({ Failed: { reason: "Code expired" } })).toEqual({
			failure: "Code expired",
			state: undefined,
		});
	});
});

test("a wrong word is named in the language of the app", async () => {
	const i18n = i18next.createInstance();
	await i18n.init({ lng: "pt", keySeparator: false, nsSeparator: false, resources: { pt: { common: pt } }, defaultNS: "common", interpolation: { escapeValue: false } });
	const t = i18n.getFixedT("pt", "common");
	const error = new Error("Operation failed: Action execution failed: Invalid input: Protocol error: Word 3 is not a word of a code: abuot");
	expect(describePairingProblem(error, t)).toBe("A palavra 3, “abuot”, não faz parte de um código. Confira a grafia.");
	expect(describePairingProblem("Session expired", t)).toBe("Session expired");
});
