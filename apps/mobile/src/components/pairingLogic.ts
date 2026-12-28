import type { TFunction } from "i18next";
import { pairingProblem, type PairJoinInput, type PairingSessionSummary } from "@wingdrive/ts-client";

export function manualPairingInput(code: string, nodeId: string): PairJoinInput | null {
	return code.trim() ? { code, node_id: nodeId.trim() || null } : null;
}

export function scannedPairingInput(data: string): { words: string; input: PairJoinInput } | null {
	let parsed: unknown;
	try {
		parsed = JSON.parse(data);
	} catch {
		const input = manualPairingInput(data, "");
		return input ? { words: data, input } : null;
	}

	if (!parsed || typeof parsed !== "object") return null;
	const words = "words" in parsed ? parsed.words : undefined;
	const code = "code" in parsed ? parsed.code : undefined;
	const display = typeof words === "string" && words.trim() ? words : code;
	if (typeof display !== "string" || !display.trim()) return null;
	const nodeId = "node_id" in parsed ? parsed.node_id : null;
	// The core needs the full QR payload for relay pairing.
	return { words: display, input: { code: data, node_id: typeof nodeId === "string" && nodeId ? nodeId : null } };
}

export function joinSessionState(sessionState: PairingSessionSummary["state"] | undefined) {
	// A failed session is over, so the form must become editable again.
	const failure = sessionState && typeof sessionState === "object" && "Failed" in sessionState
		? sessionState.Failed.reason
		: null;
	return { failure, state: failure ? undefined : sessionState };
}

const PROBLEMS = {
	nobody: "No device shows this code now. Check the words and that both devices are online, or scan the QR code.",
	word: "Word {{position}}, “{{word}}”, is not a word of a code. Check the spelling.",
	words: "These words do not make a code. Compare each one with the other device.",
	count: "A code has 12 words, and this one has {{total}}.",
} as const;

/** Why a pairing did not work, in the language of the app when the core gives a known reason. */
export function describePairingProblem(error: unknown, t: TFunction<"common">): string {
	const problem = pairingProblem(error);
	switch (problem.kind) {
		case "other":
			return problem.text;
		case "word":
			return t(PROBLEMS.word, { position: problem.position, word: problem.word });
		case "count":
			return t(PROBLEMS.count, { total: problem.count });
		default:
			return t(PROBLEMS[problem.kind]);
	}
}
