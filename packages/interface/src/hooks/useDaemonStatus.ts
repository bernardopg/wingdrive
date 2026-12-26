import { useState, useEffect, useRef } from 'react';
import { usePlatform } from '../contexts/PlatformContext';

export interface DaemonStatus {
	isConnected: boolean;
	isChecking: boolean;
	isInstalled: boolean;
	/** True during initial app startup while waiting for daemon. Once connected, stays false. */
	isStarting: boolean;
	/** Startup waited longer than STARTUP_TIMEOUT_MS without a connection. */
	startupTimedOut: boolean;
	/** The daemon the app started stopped during startup and no other one answered. */
	startupFailed: boolean;
	/** Why the last start, install or uninstall failed; null after one that worked. */
	lastError: string | null;
	/** Exit code of a daemon the app started that stopped; null while none did. */
	exitCode: number | null;
	/** Signal that ended that daemon, which then has no exit code (Linux and macOS). */
	exitSignal: number | null;
	/** Folder holding the daemon's log files, once the app reported it. */
	logsFolder: string | null;
}

/** Windows status for a program that could not load a DLL it needs. */
const STATUS_DLL_NOT_FOUND = 0xc0000135;

/** An exit code as Windows and most tools print it: `0xC0000135`, or the plain number. */
export function formatExitCode(code: number): string {
	return code < 0 || code > 0xffff ? `0x${(code >>> 0).toString(16).toUpperCase()}` : String(code);
}

/** Whether the daemon stopped because Windows could not find a DLL it loads. */
export function isMissingDll(code: number): boolean {
	return code >>> 0 === STATUS_DLL_NOT_FOUND;
}

/** Signals whose number is the same on Linux and macOS. SIGBUS is not. */
const SIGNAL_NAMES: Record<number, string> = {
	4: 'SIGILL',
	5: 'SIGTRAP',
	6: 'SIGABRT',
	8: 'SIGFPE',
	9: 'SIGKILL',
	11: 'SIGSEGV',
	15: 'SIGTERM'
};

/** A signal as its number and, when known, its name: `4 (SIGILL)`. */
export function formatSignal(signal: number): string {
	const name = SIGNAL_NAMES[signal];
	return name ? `${signal} (${name})` : String(signal);
}

/**
 * How long the startup screen stays after the daemon stopped. A daemon also stops when another
 * one, started at the same time, already opened the library; that one usually answers by then.
 */
export const STARTUP_EXIT_GRACE_MS = 3_000;

/**
 * How long the startup screen waits for the daemon. After that the app shows
 * the disconnected screen with start and install controls instead of a
 * spinner that never ends when the daemon fails to launch.
 */
export const STARTUP_TIMEOUT_MS = 45_000;

/**
 * Applies `patch` to `prev`, returning `prev` itself when nothing changes.
 *
 * The fallback poll runs every 3 s while connected, and a new object each time
 * re-rendered the whole shell and every open tab for nothing.
 */
export function patchStatus(prev: DaemonStatus, patch: Partial<DaemonStatus>): DaemonStatus {
	const keys = Object.keys(patch) as (keyof DaemonStatus)[];
	return keys.every((key) => prev[key] === patch[key]) ? prev : {...prev, ...patch};
}

export function useDaemonStatus() {
	const platform = usePlatform();
	// For Tauri, start in "starting" state. For web, assume connected.
	const isTauri = platform.platform === 'tauri';
	const [status, setStatus] = useState<DaemonStatus>({
		isConnected: !isTauri, // Web is always "connected", Tauri starts disconnected
		isChecking: false,
		isInstalled: false,
		isStarting: isTauri, // Only Tauri starts in "starting" state
		startupTimedOut: false,
		startupFailed: false,
		lastError: null,
		exitCode: null,
		exitSignal: null,
		logsFolder: null,
	});

	useEffect(() => {
		if (!status.isStarting || status.isConnected) return;
		const timer = setTimeout(() => {
			setStatus((prev) =>
				prev.isConnected
					? prev
					: patchStatus(prev, {isStarting: false, isChecking: false, startupTimedOut: true}),
			);
		}, STARTUP_TIMEOUT_MS);
		return () => clearTimeout(timer);
	}, [status.isStarting, status.isConnected]);

	const hasExited = status.exitCode !== null || status.exitSignal !== null;
	useEffect(() => {
		if (!status.isStarting || status.isConnected || !hasExited) return;
		const timer = setTimeout(() => {
			setStatus((prev) =>
				prev.isConnected
					? prev
					: patchStatus(prev, {isStarting: false, isChecking: false, startupFailed: true}),
			);
		}, STARTUP_EXIT_GRACE_MS);
		return () => clearTimeout(timer);
	}, [status.isStarting, status.isConnected, hasExited]);

	// Track if we've ever been connected - once connected, isStarting stays false
	const hasEverConnected = useRef(!isTauri);

	useEffect(() => {
		if (platform.platform !== 'tauri') {
			return;
		}

		let mounted = true;
		let listenerCleanup: (() => void) | null = null;
		let startupInterval: ReturnType<typeof setInterval> | undefined;

		const checkDaemonStatus = async () => {
			if (!mounted) return;

			try {
				const daemonStatus = await platform.getDaemonStatus?.();
				if (mounted) {
					const isRunning = daemonStatus?.is_running ?? false;
					
					if (isRunning) {
						hasEverConnected.current = true;
						clearInterval(startupInterval);
					}
					
				setStatus(prev => patchStatus(prev, {
					isConnected: isRunning,
					// Only clear isChecking if we're connected (daemon started successfully)
					isChecking: isRunning ? false : prev.isChecking,
					// Clear isStarting once we're connected
					isStarting: isRunning ? false : prev.isStarting,
					startupTimedOut: isRunning ? false : prev.startupTimedOut,
					startupFailed: isRunning ? false : prev.startupFailed,
					exitCode: isRunning ? null : (daemonStatus?.exit_code ?? null),
					exitSignal: isRunning ? null : (daemonStatus?.exit_signal ?? null),
					logsFolder: daemonStatus?.logs_folder ?? prev.logsFolder,
				}));
				}
			} catch (error) {
				if (mounted) {
					setStatus(prev => patchStatus(prev, {
						isConnected: false,
						// Don't clear isChecking on error - might still be starting
					}));
				}
			}
		};

		const setupListeners = async () => {
			const unlistenConnected = await platform.onDaemonConnected?.(() => {
				if (mounted) {
					hasEverConnected.current = true;
				setStatus(prev => patchStatus(prev, {
					isConnected: true,
					isChecking: false,
					isStarting: false, // No longer starting once connected
					startupTimedOut: false,
					startupFailed: false,
				}));
				}
			});

			const unlistenDisconnected = await platform.onDaemonDisconnected?.(() => {
				if (mounted) {
				setStatus(prev => patchStatus(prev, {
					isConnected: false,
					isChecking: false,
					// If we were ever connected before, this is a disconnection, not startup
					// Keep isStarting as is - only clear it on connect
					isStarting: hasEverConnected.current ? false : prev.isStarting,
				}));

				// Don't create additional polling - fallback interval already running
				}
			});

			const unlistenStarting = await platform.onDaemonStarting?.(() => {
				if (mounted) {
					setStatus(prev => patchStatus(prev, {
						isChecking: true,
						// If daemon is starting (e.g., user clicked restart), show startup state
						// But only if we haven't connected yet in this session
						isStarting: !hasEverConnected.current,
					}));
				}
			});

			return () => {
				unlistenConnected?.();
				unlistenDisconnected?.();
				unlistenStarting?.();
			};
		};

		// Check if daemon is installed as a service
		const checkInstallation = async () => {
			try {
				const installed = await platform.checkDaemonInstalled?.();
				if (mounted) {
					setStatus(prev => patchStatus(prev, {
						isInstalled: installed ?? false,
					}));
				}
			} catch (error) {
				console.error('[useDaemonStatus] Failed to check daemon installation:', error);
			}
		};

		// Initial checks
		checkDaemonStatus();
		checkInstallation();

		// Set up event listeners
		setupListeners()
			.then(cleanup => {
				listenerCleanup = cleanup;
				if (!mounted) {
					listenerCleanup?.();
				}
			})
			.catch(error => {
				console.error('[useDaemonStatus] Failed to set up daemon listeners:', error);
			});

		// Fallback polling only when disconnected (event listeners should handle normal case)
		const fallbackInterval = setInterval(checkDaemonStatus, 3000);
		// The connected event can fire before the listener above is registered,
		// so poll quickly until the first connection instead of waiting up to 3 s.
		// The fast poll ends with the startup wait; the 3 s poll goes on.
		let startupTimer: ReturnType<typeof setTimeout> | undefined;
		if (!hasEverConnected.current) {
			startupInterval = setInterval(checkDaemonStatus, 100);
			startupTimer = setTimeout(() => clearInterval(startupInterval), STARTUP_TIMEOUT_MS);
		}

		return () => {
			mounted = false;
			clearInterval(fallbackInterval);
			clearInterval(startupInterval);
			clearTimeout(startupTimer);
			listenerCleanup?.();
		};
	}, [platform]);

	const describe = (error: unknown) => (error instanceof Error ? error.message : String(error));

	const startDaemon = async () => {
		try {
			await platform.startDaemonProcess?.();
			setStatus(prev => patchStatus(prev, {lastError: null}));
		} catch (error) {
			console.error('Failed to start daemon:', error);
			setStatus(prev => patchStatus(prev, {
				isChecking: false,
				lastError: describe(error),
			}));
		}
	};

	const installAndStartDaemon = async (): Promise<boolean> => {
		try {
			await platform.installDaemonService?.();
			setStatus(prev => patchStatus(prev, {
				isInstalled: true,
				lastError: null,
			}));
			return true;
		} catch (error) {
			console.error('[useDaemonStatus] Failed to install daemon service:', error);
			setStatus(prev => patchStatus(prev, {
				isChecking: false,
				lastError: describe(error),
			}));
			return false;
		}
	};

	/** Removes the login service. The running daemon is left alone. */
	const uninstallDaemon = async (): Promise<boolean> => {
		try {
			await platform.uninstallDaemonService?.();
			setStatus(prev => patchStatus(prev, {
				isInstalled: false,
				lastError: null,
			}));
			return true;
		} catch (error) {
			console.error('[useDaemonStatus] Failed to uninstall daemon service:', error);
			setStatus(prev => patchStatus(prev, {lastError: describe(error)}));
			return false;
		}
	};

	const openLogsFolder = async () => {
		try {
			await platform.openDaemonLogsFolder?.();
		} catch (error) {
			setStatus(prev => patchStatus(prev, {lastError: describe(error)}));
		}
	};

	return {
		...status,
		canOpenLogsFolder: Boolean(platform.openDaemonLogsFolder),
		openLogsFolder,
		startDaemon,
		installAndStartDaemon,
		uninstallDaemon,
	};
}