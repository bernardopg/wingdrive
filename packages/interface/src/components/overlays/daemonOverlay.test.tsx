import {afterEach, describe, expect, mock, test} from 'bun:test';
import {allByRole, button, cleanup, click, fakePlatform, mount, run, waitFor, waitForText} from '../../__tests__/harness';
import type {Platform} from '../../contexts/PlatformContext';

const {STARTUP_EXIT_GRACE_MS, useDaemonStatus} = await import('../../hooks/useDaemonStatus');
const {DaemonDisconnectedOverlay} = await import('./DaemonDisconnectedOverlay');

afterEach(cleanup);

let status: ReturnType<typeof useDaemonStatus>;
function Screen() {
	status = useDaemonStatus();
	return <DaemonDisconnectedOverlay daemonStatus={status} />;
}

interface Host {
	platform: Platform;
	connect(): void;
	disconnect(): void;
	starting(): void;
}

/** A desktop host whose daemon events the test fires by hand. */
function host(overrides: Partial<Platform> = {}): Host {
	const listeners: Record<string, Array<() => void>> = {connected: [], disconnected: [], starting: []};
	const on = (name: string) => async (callback: () => void) => {
		listeners[name]!.push(callback);
		return () => {
			listeners[name] = listeners[name]!.filter(listener => listener !== callback);
		};
	};
	const fire = (name: string) => () => listeners[name]!.forEach(listener => listener());
	return {
		platform: fakePlatform({
			platform: 'tauri',
			getDaemonStatus: async () => ({is_running: false}),
			checkDaemonInstalled: async () => false,
			onDaemonConnected: on('connected'),
			onDaemonDisconnected: on('disconnected'),
			onDaemonStarting: on('starting'),
			...overrides
		} as unknown as Partial<Platform>),
		connect: fire('connected'),
		disconnect: fire('disconnected'),
		starting: fire('starting')
	};
}

const serviceBox = () => document.body.querySelector<HTMLInputElement>('input[type="checkbox"]')!;

describe('connection state', () => {
	test('the web host counts as connected and shows no overlay', async () => {
		const view = await mount(<Screen />, {platform: fakePlatform({platform: 'web'})});
		expect(status.isConnected).toBe(true);
		expect(status.isStarting).toBe(false);
		expect(view.host.textContent).toBe('');
	});

	test('the desktop starts disconnected and connects when the daemon reports running', async () => {
		let running = false;
		const desktop = host({getDaemonStatus: async () => ({is_running: running})} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		expect(status.isConnected).toBe(false);
		expect(status.isStarting).toBe(true);
		await waitForText('Daemon Disconnected');

		running = true;
		await waitFor(() => status.isConnected, 'the poll to see the daemon');
		expect(status.isStarting).toBe(false);
		expect(document.body.textContent).not.toContain('Daemon Disconnected');
	});

	test('a host that cannot open the logs offers only the restart', async () => {
		await mount(<Screen />, {platform: host().platform});
		await waitForText('Daemon Disconnected');
		const restart = button(/^(Restart Daemon|Starting Daemon)/);
		expect([...restart.parentElement!.querySelectorAll('button')]).toEqual([restart as HTMLButtonElement]);
	});

	test('a disconnect after a connection is not a new startup', async () => {
		const desktop = host();
		await mount(<Screen />, {platform: desktop.platform});
		await run(desktop.connect);
		expect(status.isConnected).toBe(true);

		await run(desktop.disconnect);
		expect(status.isConnected).toBe(false);
		expect(status.isStarting).toBe(false);
		await waitForText('Daemon Disconnected');

		// A restart the user asked for shows progress, not the first-run startup screen.
		await run(desktop.starting);
		expect(status.isChecking).toBe(true);
		expect(status.isStarting).toBe(false);
		expect((button('Starting daemon...') as HTMLButtonElement).disabled).toBe(true);
	});

	test('a host that cannot report status keeps the overlay up', async () => {
		const desktop = host({
			getDaemonStatus: async () => {
				throw new Error('ipc closed');
			}
		} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await waitForText('Daemon Disconnected');
		expect(status.isConnected).toBe(false);
	});
});

describe('a daemon that stops during startup', () => {
	test('a crash ends the startup screen long before the timeout and names the signal', async () => {
		const desktop = host({
			getDaemonStatus: async () => ({is_running: false, exit_code: null, exit_signal: 4, logs_folder: '/data/logs'})
		} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await waitForText('stopped by signal 4 (SIGILL)');
		// Another daemon may still answer during the grace period.
		expect(status.isStarting).toBe(true);

		await waitFor(() => !status.isStarting, 'the startup screen to end', STARTUP_EXIT_GRACE_MS + 2000);
		expect(status.startupFailed).toBe(true);
		expect(status.startupTimedOut).toBe(false);
		await waitForText('Daemon Did Not Start');
		await waitForText('/data/logs');
	}, 10_000);

	test('a daemon started elsewhere still connects and clears the failure', async () => {
		let answer: object = {is_running: false, exit_code: 1};
		const desktop = host({getDaemonStatus: async () => answer} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await waitFor(() => status.startupFailed, 'the failure', STARTUP_EXIT_GRACE_MS + 2000);

		answer = {is_running: true};
		await waitFor(() => status.isConnected, 'the other daemon');
		expect(status.startupFailed).toBe(false);
		expect(status.exitCode).toBeNull();
	}, 10_000);
});

describe('controls', () => {
	test('restart asks the host to start the daemon', async () => {
		const startDaemonProcess = mock(async () => {});
		const desktop = host({startDaemonProcess} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await click(button('Restart Daemon'));
		expect(startDaemonProcess).toHaveBeenCalledTimes(1);
		expect(allByRole('alert')).toHaveLength(0);
	});

	test('a daemon that cannot be started says why', async () => {
		const desktop = host({
			startDaemonProcess: async () => {
				throw new Error('wing-daemon not found in PATH');
			}
		} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await click(button('Restart Daemon'));
		await waitForText('wing-daemon not found in PATH');
		expect(status.isChecking).toBe(false);
	});

	test('the service box reflects what is installed, and installs on tick', async () => {
		const installDaemonService = mock(async () => {});
		const desktop = host({installDaemonService} as unknown as Partial<Platform>);
		const view = await mount(<Screen />, {platform: desktop.platform});
		expect(serviceBox().checked).toBe(false);
		expect(view.text()).toContain('Temporary');

		await click(serviceBox());
		await waitFor(() => status.isInstalled, 'the service to be installed');
		expect(installDaemonService).toHaveBeenCalledTimes(1);
		expect(serviceBox().checked).toBe(true);
		expect(view.text()).toContain('Persistent');
	});

	test('an install that fails unticks the box and says why', async () => {
		const desktop = host({
			installDaemonService: async () => {
				throw new Error('systemd user session unavailable');
			}
		} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await click(serviceBox());
		await waitForText('systemd user session unavailable');
		expect(serviceBox().checked).toBe(false);
		expect(status.isInstalled).toBe(false);
	});

	test('unticking removes the service and the badge follows', async () => {
		const uninstallDaemonService = mock(async () => {});
		const desktop = host({checkDaemonInstalled: async () => true, uninstallDaemonService} as unknown as Partial<Platform>);
		const view = await mount(<Screen />, {platform: desktop.platform});
		await waitFor(() => status.isInstalled, 'the installed state');
		expect(view.text()).toContain('Persistent');

		await click(serviceBox());
		await waitFor(() => !status.isInstalled, 'the service to be removed');
		expect(uninstallDaemonService).toHaveBeenCalledTimes(1);
		expect(view.text()).toContain('Temporary');
	});

	test('a removal that fails keeps the box ticked and says why', async () => {
		const desktop = host({
			checkDaemonInstalled: async () => true,
			uninstallDaemonService: async () => {
				throw new Error('unit file is read-only');
			}
		} as unknown as Partial<Platform>);
		await mount(<Screen />, {platform: desktop.platform});
		await waitFor(() => status.isInstalled, 'the installed state');
		await click(serviceBox());
		await waitForText('unit file is read-only');
		expect(serviceBox().checked).toBe(true);
		expect(status.isInstalled).toBe(true);
	});
});
