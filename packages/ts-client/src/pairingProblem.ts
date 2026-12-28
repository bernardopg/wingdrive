/** What the layers of the core put before the reason of an error. */
const WRAPPERS =
	/^(?:(?:Error|Operation failed|Action execution failed|Internal error|Invalid input|Protocol error|Connection failed|Transport error): )+/;

export type PairingProblem =
	| {kind: 'nobody'}
	| {kind: 'word'; position: number; word: string}
	| {kind: 'words'}
	| {kind: 'count'; count: number}
	| {kind: 'other'; text: string};

/**
 * Why a pairing did not start or stopped, from the message of the core. Clients translate the
 * kinds; `other` keeps the text of the core without the names of its layers.
 */
export function pairingProblem(error: unknown): PairingProblem {
	const text = String(error instanceof Error ? error.message : error).replace(WRAPPERS, '');
	if (text.includes('No device shows this code now')) return {kind: 'nobody'};
	if (text.includes('These words do not make a code')) return {kind: 'words'};
	const word = /^Word (\d+) is not a word of a code: (.+)$/s.exec(text);
	if (word) return {kind: 'word', position: Number(word[1]), word: word[2]};
	const count = /^A code has 12 words, and this one has (\d+)$/.exec(text);
	if (count) return {kind: 'count', count: Number(count[1])};
	return {kind: 'other', text};
}
