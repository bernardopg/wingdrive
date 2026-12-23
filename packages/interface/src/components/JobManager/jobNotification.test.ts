import {afterEach, describe, expect, test} from 'bun:test';

import {alertOnce, buildJobNotification, completionSound} from './jobNotification';

const t = (key: string) => `t(${key})`;

test('copies have a sound of their own', () => {
	expect(completionSound('file_copy')).toBe('copy');
	expect(completionSound('delete_files')).toBe('jobDone');
});

describe('buildJobNotification', () => {
	test('a finished job is a transfer.complete notification', () => {
		expect(buildJobNotification('completed', "Copying 'a.txt'", t)).toEqual({
			title: 't(dialogs:jobs.notificationCompleted)',
			body: "Copying 'a.txt'",
			kind: 'transferComplete',
			openLabel: 't(dialogs:jobs.notificationOpen)',
			silent: true
		});
	});

	test('a failed job is a transfer.error notification', () => {
		const request = buildJobNotification('failed', "Moving 'b'", t);
		expect(request.title).toBe('t(dialogs:jobs.jobFailed)');
		expect(request.kind).toBe('transferError');
	});
});

describe('alertOnce', () => {
	const original = Object.getOwnPropertyDescriptor(navigator, 'locks');
	afterEach(() => {
		if (original) Object.defineProperty(navigator, 'locks', original);
		else Reflect.deleteProperty(navigator, 'locks');
	});

	/** The part of the Web Locks API `alertOnce` uses, shared by "windows" of this test. */
	function installLocks() {
		const held = new Set<string>();
		const request = async (
			name: string,
			_options: LockOptions,
			callback: (lock: {name: string} | null) => Promise<void>
		) => {
			if (held.has(name)) return callback(null);
			held.add(name);
			await callback({name});
			held.delete(name);
		};
		Object.defineProperty(navigator, 'locks', {configurable: true, value: {request}});
	}

	test('only one window announces an event, and a focused window wins', async () => {
		installLocks();
		const announced: string[] = [];
		alertOnce('job-1', false, () => announced.push('background window'));
		alertOnce('job-1', true, () => announced.push('focused window'));
		alertOnce('job-2', false, () => announced.push('another job'));
		await new Promise((resolve) => setTimeout(resolve, 250));
		expect(announced).toEqual(['focused window', 'another job']);
	});

	test('announces at once where the browser has no locks', () => {
		Object.defineProperty(navigator, 'locks', {configurable: true, value: undefined});
		let announced = 0;
		alertOnce('job-3', false, () => announced++);
		expect(announced).toBe(1);
	});
});
