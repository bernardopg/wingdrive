import {describe, expect, it} from 'bun:test';

import {isErrorResult, pairTranscriptSteps, tryParseJson, type TranscriptStep} from '../types';

describe('tryParseJson', () => {
	it('returns plain objects only', () => {
		expect(tryParseJson('{"a":1}')).toEqual({a: 1});
		expect(tryParseJson('[1,2]')).toBeNull();
		expect(tryParseJson('null')).toBeNull();
		expect(tryParseJson('42')).toBeNull();
		expect(tryParseJson('not json')).toBeNull();
		expect(tryParseJson('   ')).toBeNull();
		expect(tryParseJson('')).toBeNull();
	});
});

describe('isErrorResult', () => {
	it('detects structured errors', () => {
		expect(isErrorResult('', {error: 'boom'})).toBe(true);
		expect(isErrorResult('', {status: 'error'})).toBe(true);
		expect(isErrorResult('', {success: false})).toBe(true);
		expect(isErrorResult('', {exit_code: 2})).toBe(true);
		expect(isErrorResult('', {exit_code: 0})).toBe(false);
	});

	it('detects error prefixes in plain text, ignoring case', () => {
		expect(isErrorResult('Error: missing file', null)).toBe(true);
		expect(isErrorResult('ERROR - timeout', null)).toBe(true);
		expect(isErrorResult('failed: no route', null)).toBe(true);
		expect(isErrorResult('Toolset error: crashed', null)).toBe(true);
		expect(isErrorResult('All good, no error: here', null)).toBe(false);
	});
});

describe('pairTranscriptSteps', () => {
	it('pairs tool calls with their results by call id and keeps the text order', () => {
		const steps: TranscriptStep[] = [
			{type: 'user_text', text: 'hi'},
			{type: 'system_text', text: 'sys'},
			{
				type: 'action',
				content: [
					{type: 'text', text: 'Let me look'},
					{type: 'tool_call', id: 'a', name: 'shell', args: '{"command":"ls"}'},
					{type: 'tool_call', id: 'b', name: 'shell', args: 'raw args'},
					{type: 'tool_call', id: 'c', name: 'file_read', args: '{}'},
				],
			},
			// Results may arrive before or after their call.
			{type: 'tool_result', call_id: 'b', name: 'shell', text: 'Error: denied'},
			{type: 'tool_result', call_id: 'a', name: 'shell', text: '{"exit_code":0}'},
		];

		const items = pairTranscriptSteps(steps);
		expect(items.map((i) => i.kind)).toEqual(['text', 'tool', 'tool', 'tool']);
		const [text, a, b, c] = items;
		expect(text).toEqual({kind: 'text', text: 'Let me look'});
		if (a!.kind !== 'tool' || b!.kind !== 'tool' || c!.kind !== 'tool') throw new Error('expected tools');
		expect(a.pair).toMatchObject({id: 'a', args: {command: 'ls'}, result: {exit_code: 0}, status: 'completed'});
		expect(b.pair).toMatchObject({id: 'b', args: null, argsRaw: 'raw args', result: null, status: 'error'});
		expect(c.pair).toMatchObject({id: 'c', resultRaw: null, result: null, status: 'running'});
	});
});
