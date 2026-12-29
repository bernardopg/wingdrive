#!/usr/bin/env bun

/**
 * Development script that:
 * 1. Starts Vite dev server
 * 2. Builds the daemon (dev profile)
 * 3. Starts the daemon
 * 4. Waits for it to be ready
 * 5. Cleans up daemon on exit
 *
 * Vite starts first because the Tauri CLI gives up on devUrl after a fixed
 * 180s, which a cold daemon build exceeds.
 */
import {execSync, spawn} from 'child_process';
import {copyFileSync, existsSync, readFileSync} from 'fs';
import {connect} from 'net';
import {platform} from 'os';
import {dirname, join, resolve} from 'path';
import {fileURLToPath} from 'url';

// Get script directory
const __filename = fileURLToPath(import.meta.url);
const __dirname = dirname(__filename);

// Detect Platform
const IS_WIN = platform() === 'win32';

// Paths relative to this script (apps/tauri/scripts/)
// Script is at: PROJECT_ROOT/apps/tauri/scripts/
// So PROJECT_ROOT is: ../../../
const PROJECT_ROOT = resolve(__dirname, '../../../');

// Resolve target directory from Cargo config (supports custom target-dir)
function getCargoTargetDir(): string {
	try {
		const output = execSync('cargo metadata --format-version 1 --no-deps', {
			cwd: PROJECT_ROOT,
			encoding: 'utf8',
			stdio: ['pipe', 'pipe', 'pipe']
		});
		const metadata = JSON.parse(output);
		return metadata.target_directory;
	} catch {
		return join(PROJECT_ROOT, 'target');
	}
}

const BIN_NAME = IS_WIN ? 'wing-daemon.exe' : 'wing-daemon';
const DAEMON_BIN = join(getCargoTargetDir(), 'debug', BIN_NAME);

const DATA_DIR = process.env.WINGDRIVE_DATA_DIR;
const INSTANCE = process.env.WINGDRIVE_INSTANCE;

if (!DATA_DIR || !INSTANCE) {
	throw new Error(
		'WINGDRIVE_DATA_DIR and WINGDRIVE_INSTANCE are required. Start development with `just dev-desktop`.'
	);
}

if (!/^[A-Za-z0-9_-]{1,64}$/.test(INSTANCE)) {
	throw new Error(
		'WINGDRIVE_INSTANCE must contain only letters, numbers, hyphens, and underscores.'
	);
}

const INSTANCE_DIR = join(DATA_DIR, 'instances', INSTANCE);

function readJson(path: string): any {
	try {
		return JSON.parse(readFileSync(path, 'utf8'));
	} catch {
		return null;
	}
}

/** The device ID of the daemon on `port`, or null when none answers. */
function deviceIdAt(port: number): Promise<string | null> {
	return new Promise((resolve) => {
		const socket = connect(port, '127.0.0.1');
		let answer = '';
		const finish = () => {
			socket.destroy();
			try {
				resolve(JSON.parse(answer.split('\n')[0]).JsonOk.device_info.id ?? null);
			} catch {
				resolve(null);
			}
		};
		socket.setTimeout(5000, finish);
		socket.on('error', finish);
		socket.on('end', finish);
		socket.on('connect', () => {
			const request = {Query: {method: 'query:core.status', library_id: null, payload: null}};
			socket.write(JSON.stringify(request) + '\n');
		});
		socket.on('data', (chunk) => {
			answer += chunk;
			if (answer.includes('\n')) finish();
		});
	});
}

/**
 * Where this instance's daemon answers. It records its port in daemon.lock
 * (crates/daemon-address). After a crash another daemon can have that port, so
 * the device ID decides.
 */
async function findDaemon(): Promise<string | null> {
	const port = readJson(join(INSTANCE_DIR, 'daemon.lock'))?.port;
	const own = readJson(join(INSTANCE_DIR, 'device.json'))?.id;
	if (!port || !own || (await deviceIdAt(port)) !== own) return null;
	return `127.0.0.1:${port}`;
}

let daemonProcess: any = null;
let viteProcess: any = null;
let startedDaemon = false;

// Cleanup function
function cleanup() {
	console.log('\nCleaning up...');

	if (viteProcess) {
		console.log('Stopping Vite...');
		viteProcess.kill();
	}

	if (daemonProcess && startedDaemon) {
		console.log('Stopping daemon (started by us)...');
		daemonProcess.kill();
	} else if (!startedDaemon) {
		console.log('Leaving existing daemon running...');
	}

	process.exit(0);
}

// Handle signals
process.on('SIGINT', cleanup);
process.on('SIGTERM', cleanup);

async function main() {
	// Start Vite
	console.log('Starting Vite dev server...');

	// Use 'bun' explicitly, with shell true for Windows compatibility
	viteProcess = spawn('bun', ['run', 'dev'], {
		stdio: 'inherit',
		shell: IS_WIN
	});

	const runningAt = await findDaemon();

	if (runningAt) {
		console.log(
			`Daemon already running at ${runningAt}, skipping build and using existing instance`
		);
		startedDaemon = false;
	} else {
		console.log('Building daemon (dev profile)...');
		console.log('Project root:', PROJECT_ROOT);
		console.log('Daemon binary:', DAEMON_BIN);

		// Build daemon with media support; without ffmpeg no thumbnails are generated
		// On Windows, the binary target name is still just "wing-daemon" (Cargo handles the .exe)
		const build = spawn('cargo', ['build', '--bin', 'wing-daemon', '--features', 'ffmpeg,heif'], {
			cwd: PROJECT_ROOT,
			stdio: 'inherit',
			shell: IS_WIN // shell: true is often needed on Windows for spawn to work correctly
		});

		await new Promise<void>((resolve, reject) => {
			build.on('exit', (code) => {
				if (code === 0) {
					resolve();
				} else {
					reject(new Error(`Daemon build failed with code ${code}`));
				}
			});
		});

		const elevateBuild = spawn('cargo', ['build', '--bin', 'wing-elevate'], {
			cwd: PROJECT_ROOT,
			stdio: 'inherit',
			shell: IS_WIN
		});

		await new Promise<void>((resolve, reject) => {
			elevateBuild.on('exit', (code) => {
				if (code === 0) {
					resolve();
				} else {
					reject(new Error(`wing-elevate build failed with code ${code}`));
				}
			});
		});

		console.log('Daemon built successfully');
		// Start daemon
		console.log(
			`Starting isolated daemon instance ${INSTANCE} in ${DATA_DIR}...`
		);
		startedDaemon = true;

		// Verify binary exists
		if (!existsSync(DAEMON_BIN)) {
			throw new Error(`Daemon binary not found at: ${DAEMON_BIN}`);
		}

		const depsLibPath = join(PROJECT_ROOT, 'apps/.deps/lib');
		const depsBinPath = join(PROJECT_ROOT, 'apps/.deps/bin');

		// tauri-build copies its sidecar over target/debug/wing-daemon.exe, and Windows
		// refuses to overwrite a running executable. Running a per-instance copy keeps
		// that path writable. The copy stays beside the DLLs that xtask placed there.
		let daemonExecutable = DAEMON_BIN;
		if (IS_WIN) {
			daemonExecutable = join(dirname(DAEMON_BIN), `wing-daemon-${INSTANCE}.exe`);
			copyFileSync(DAEMON_BIN, daemonExecutable);
		}

		daemonProcess = spawn(
			daemonExecutable,
			['--data-dir', DATA_DIR, '--instance', INSTANCE],
			{
				cwd: PROJECT_ROOT,
				stdio: ['ignore', 'pipe', 'pipe'],
				env: {
					...process.env,
					LD_LIBRARY_PATH: [depsLibPath, process.env.LD_LIBRARY_PATH].filter(Boolean).join(':'),
					// macOS library path
					DYLD_LIBRARY_PATH: depsLibPath,
					// Windows: Add DLLs directory to PATH
					PATH: IS_WIN
						? `${depsBinPath};${process.env.PATH || ''}`
						: process.env.PATH
				}
			}
		);

		// Log daemon output
		daemonProcess.stdout.on('data', (data: Buffer) => {
			const lines = data.toString().trim().split('\n');
			for (const line of lines) {
				console.log(`[daemon] ${line}`);
			}
		});

		daemonProcess.stderr.on('data', (data: Buffer) => {
			const lines = data.toString().trim().split('\n');
			for (const line of lines) {
				console.log(`[daemon] ${line}`);
			}
		});

		// Wait for daemon to be ready
		console.log('Waiting for daemon to be ready...');
		let readyAt: string | null = null;
		for (let i = 0; i < 30 && !readyAt; i++) {
			if (i > 0) await new Promise((resolve) => setTimeout(resolve, 1000));
			readyAt = await findDaemon();
		}
		if (!readyAt) {
			throw new Error('Daemon failed to start (connection not available)');
		}
		console.log(`Daemon ready at ${readyAt}`);
	}

	// Keep running
	await new Promise(() => {});
}

main().catch((error) => {
	console.error('Error:', error);
	cleanup();
	process.exit(1);
});
