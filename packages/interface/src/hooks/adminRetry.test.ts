import {describe, expect, test} from 'bun:test';

import {isPermissionError} from './adminRetry';

describe('isPermissionError', () => {
	test('recognizes the ways a permission failure reaches the UI', () => {
		for (const message of [
			'/etc/hosts: Permission denied',
			'Failed to create /opt/x: Permission denied (os error 13)',
			'Operation not permitted (os error 1)',
			'EACCES: open failed',
			'C:\\Users\\me\\notes.txt: Access is denied. (os error 5)',
			'C:\\Users\\me\\notes.txt: Acesso negado. (os error 5)',
			'A required privilege is not held by the client. (os error 1314)'
		]) {
			expect(isPermissionError(message)).toBe(true);
		}
	});

	test('ignores other failures', () => {
		for (const message of [
			'No such file or directory (os error 2)',
			'os error 10',
			'Disk full',
			'Input/output error (os error 5)',
			'os error 50'
		]) {
			expect(isPermissionError(message)).toBe(false);
		}
	});
});
