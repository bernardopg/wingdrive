import type { PairJoinInput, PairingSessionSummary } from "@wingdrive/ts-client";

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
