import {afterEach, expect, mock, test} from 'bun:test';
import type {DeviceInfo, UpdateDeviceInput} from '@wingdrive/ts-client';
import {act, button, cleanup, click, fakeDaemon, fakePlatform, mount, press, type, waitFor, waitForText} from '../../__tests__/harness';
import type {DesktopSettings, FileChooserPortalStatus, Platform} from '../../contexts/PlatformContext';

const {GeneralSettings} = await import('./GeneralSettings');
const {Toaster} = await import('@wingdrive/primitives');

afterEach(cleanup);

const device: DeviceInfo = {
	id: 'device-1', name: 'Photo laptop', slug: 'photo-laptop', os: 'linux',
	hardware_model: null, created_at: '2026-12-01T10:00:00Z'
};
const desktop: DesktopSettings = {
	keep_in_background: true, start_at_login: false, start_minimized: false,
	check_for_updates: false, terminal_command: null
};
const chooser: FileChooserPortalStatus = {
	enabled: false, config_file: '/test/portals.conf', value: null, backend_installed: true
};

function control<T extends HTMLElement>(label: string): T {
	const labelNode = [...document.querySelectorAll('label')].find(node => node.textContent?.trim() === label);
	if (!labelNode?.control) throw new Error(`Missing control for ${label}`);
	return labelNode.control as T;
}

function settings(overrides: {platform?: Partial<Platform>; daemon?: ReturnType<typeof fakeDaemon>} = {}) {
	const daemon = overrides.daemon ?? fakeDaemon({
		'query:core.status': {
			device_info: device, version: '3.12.0', built_at: '2026-12-01T10:00:00Z',
			system: {data_directory: '/test/wingdrive'}
		},
		'query:config.app.get': null
	});
	return mount(<><GeneralSettings /><Toaster /></>, {daemon, platform: fakePlatform(overrides.platform)});
}

test('validates the device identifier, then saves a trimmed device name', async () => {
	let saved = device;
	const daemon = fakeDaemon({
		'query:core.status': () => ({device_info: saved}),
		'query:config.app.get': null,
		'action:device.update.input': (input: unknown) => {
			const update = input as UpdateDeviceInput;
			saved = {...saved, name: update.name ?? saved.name, slug: update.slug ?? saved.slug};
			return saved;
		}
	});
	await settings({daemon});
	const name = control<HTMLInputElement>('Device Name');
	const identifier = control<HTMLInputElement>('Device identifier');
	expect(name.value).toBe('Photo laptop');
	await type(name, '  Archive laptop  ');
	await type(identifier, 'bad slug');
	await click(button('Save Changes'));
	await waitForText('Use only letters, numbers and hyphens');
	expect(identifier.getAttribute('aria-invalid')).toBe('true');
	expect(document.getElementById(identifier.getAttribute('aria-describedby')!)?.getAttribute('role')).toBe('alert');
	expect(daemon.callsTo('action:device.update.input')).toEqual([]);

	await type(identifier, 'archive-laptop');
	await click(button('Save Changes'));
	await waitForText('Device settings saved');
	expect(daemon.callsTo('action:device.update.input')).toEqual([{name: 'Archive laptop', slug: 'archive-laptop'}]);
	expect(name.value).toBe('Archive laptop');
	expect(daemon.callsTo('query:core.status').length).toBeGreaterThan(1);
}, 15_000);

test('only enables minimized login with the tray and login startup enabled', async () => {
	const setDesktopSettings = mock(async (next: DesktopSettings) => next);
	await settings({platform: {getDesktopSettings: async () => desktop, setDesktopSettings}});
	const minimized = control<HTMLButtonElement>('Start minimized in the tray');
	const startAtLogin = control<HTMLButtonElement>('Start at login');
	const background = control<HTMLButtonElement>('Keep running in the background');
	expect(minimized.disabled).toBe(true);
	await click(startAtLogin);
	expect(startAtLogin.getAttribute('aria-checked')).toBe('true');
	expect(minimized.disabled).toBe(false);
	await click(minimized);
	expect(minimized.getAttribute('aria-checked')).toBe('true');
	await click(background);
	expect(minimized.disabled).toBe(true);
	expect(minimized.getAttribute('aria-checked')).toBe('false');
	expect(setDesktopSettings.mock.calls.map(([next]) => next)).toEqual([
		{...desktop, start_at_login: true},
		{...desktop, start_at_login: true, start_minimized: true},
		{...desktop, start_at_login: true, start_minimized: true, keep_in_background: false}
	]);
}, 15_000);

test('saves a terminal command on Enter and discards the next edit on Escape', async () => {
	const setDesktopSettings = mock(async (next: DesktopSettings) => next);
	await settings({platform: {getDesktopSettings: async () => desktop, setDesktopSettings}});
	const terminal = control<HTMLInputElement>('Terminal');
	await act(async () => terminal.focus());
	await type(terminal, '  kitty --single-instance  ');
	await press(terminal, 'Enter');
	await waitFor(() => terminal.value === 'kitty --single-instance', 'the saved terminal command');
	expect(setDesktopSettings).toHaveBeenCalledWith({...desktop, terminal_command: 'kitty --single-instance'});

	await act(async () => terminal.focus());
	await type(terminal, 'not saved');
	await press(terminal, 'Escape');
	await act(async () => terminal.blur());
	expect(terminal.value).toBe('kitty --single-instance');
	expect(setDesktopSettings).toHaveBeenCalledTimes(1);
}, 15_000);

test('reports a refused file chooser change and keeps the switch off', async () => {
	const setFileChooserPortal = mock(async (_enabled: boolean) => {throw new Error('portal denied');});
	await settings({platform: {getFileChooserPortal: async () => chooser, setFileChooserPortal}});
	const portal = control<HTMLButtonElement>('Use WingDrive to pick files in other apps');
	expect(portal.getAttribute('aria-checked')).toBe('false');
	await click(portal);
	await waitForText('Could not change the file chooser: portal denied');
	expect(setFileChooserPortal).toHaveBeenCalledWith(true);
	expect(portal.getAttribute('aria-checked')).toBe('false');
	expect(portal.disabled).toBe(false);
}, 15_000);

test('only sends reset after the platform confirmation', async () => {
	const daemon = fakeDaemon({
		'query:config.app.get': null,
		'action:core.reset.input': {success: false, message: 'database is busy', remaining: []}
	});
	let confirmReset: ((answer: boolean) => void) | undefined;
	const confirm = mock<Platform['confirm']>((_message, callback) => {confirmReset = callback;});
	await settings({daemon, platform: {confirm}});
	await click(button('Reset'));
	expect(confirm).toHaveBeenCalledWith(expect.stringContaining('permanently delete'), expect.any(Function));
	await act(async () => confirmReset?.(false));
	expect(daemon.callsTo('action:core.reset.input')).toEqual([]);
	await click(button('Reset'));
	await act(async () => confirmReset?.(true));
	await waitForText('Could not reset the data: database is busy');
	expect(daemon.callsTo('action:core.reset.input')).toEqual([{confirm: true}]);
}, 15_000);

test('names what a reset had to leave', async () => {
	const daemon = fakeDaemon({'query:config.app.get': null});
	await settings({daemon, platform: {confirm: (_message, callback) => callback(true)}});
	const partial = 'Data has been reset, except for files that are in use: ';
	for (const [kept, remaining, messages] of [
		[['Taxes'], [], ['The library Taxes stays, because another WingDrive has it open']],
		[['Photos', 'Taxes'], [], ['another WingDrive has them open: Photos, Taxes.']],
		[[], [], ['Data has been reset. Please restart the application.']],
		[[], ['logs', 'secrets.redb'], [`${partial}logs, secrets.redb.`]],
		[
			['Work'],
			['libraries/Stuck.winglibrary'],
			['The library Work stays', `${partial}libraries/Stuck.winglibrary.`]
		]
	] as const) {
		daemon.answer('action:core.reset.input', {
			success: remaining.length === 0,
			message: 'done',
			kept_libraries: kept,
			remaining
		});
		await click(button('Reset'));
		for (const message of messages) await waitForText(message);
	}
}, 15_000);
