import {expect, test} from 'bun:test';
import {formatExitCode, isMissingDll, patchStatus, type DaemonStatus} from './useDaemonStatus';

const connected: DaemonStatus = {
	isConnected: true,
	isChecking: false,
	isInstalled: false,
	isStarting: false,
	startupTimedOut: false,
	lastError: null,
	exitCode: null,
	logsFolder: null
};

test('a poll that changes nothing keeps the same status object', () => {
	expect(patchStatus(connected, {isConnected: true, isChecking: false, isStarting: false})).toBe(connected);
});

test('a changed field makes a new status and leaves the old one alone', () => {
	const next = patchStatus(connected, {isConnected: false});
	expect(next).not.toBe(connected);
	expect(next).toEqual({...connected, isConnected: false});
	expect(connected.isConnected).toBe(true);
});

test('a Windows status code prints in hex, a plain exit code as a number', () => {
	expect(formatExitCode(-1073741515)).toBe('0xC0000135');
	expect(formatExitCode(101)).toBe('101');
});

test('0xC0000135 reads as a missing DLL, whichever sign it arrives with', () => {
	expect(isMissingDll(-1073741515)).toBe(true);
	expect(isMissingDll(0xc0000135)).toBe(true);
	expect(isMissingDll(1)).toBe(false);
});
