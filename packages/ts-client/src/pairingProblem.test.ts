import {describe, expect, test} from 'bun:test';
import {pairingProblem} from './pairingProblem';

const wrapped = (reason: string) =>
	new Error(`Operation failed: Action execution failed: Invalid input: Protocol error: ${reason}`);

describe('pairingProblem', () => {
	test('names the word that is wrong', () => {
		expect(pairingProblem(wrapped('Word 12 is not a word of a code: abuot'))).toEqual({
			kind: 'word',
			position: 12,
			word: 'abuot'
		});
	});
	test('knows the other mistakes of a person', () => {
		expect(pairingProblem(wrapped('A code has 12 words, and this one has 11'))).toEqual({kind: 'count', count: 11});
		expect(
			pairingProblem(wrapped('These words do not make a code. Compare each one with the other device'))
		).toEqual({kind: 'words'});
		expect(
			pairingProblem('Connection failed: No device shows this code now. Check the words and that both devices are online')
		).toEqual({kind: 'nobody'});
	});
	test('keeps any other reason without the layers of the core', () => {
		expect(pairingProblem(wrapped('Session expired'))).toEqual({kind: 'other', text: 'Session expired'});
		expect(pairingProblem('plain')).toEqual({kind: 'other', text: 'plain'});
	});
});
