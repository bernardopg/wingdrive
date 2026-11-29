import {afterEach, describe, expect, it} from 'bun:test';
import {mkdtempSync, rmSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join} from 'node:path';

import {WingDriveClient} from '../client';
import {TcpSocketTransport, UnixSocketTransport} from '../transport';

// Bun's Unix socket server is not available on the Windows runners.
const describeUnix = process.platform === 'win32' ? describe.skip : describe;

describeUnix('UnixSocketTransport', () => {
	let dir = '';
	afterEach(() => {
		if (dir) rmSync(dir, {recursive: true, force: true});
		dir = '';
	});

	function socketPath() {
		dir = mkdtempSync(join(tmpdir(), 'wing-ts-client-'));
		return join(dir, 'daemon.sock');
	}

	it('sends a JSON line and resolves the first response line', async () => {
		const path = socketPath();
		const requests: string[] = [];
		const server = Bun.listen({
			unix: path,
			socket: {
				data(socket, data) {
					requests.push(new TextDecoder().decode(data));
					// The response arrives in two chunks; only a full line resolves.
					socket.write('{"json":');
					socket.write('{"ok":true}}\nignored\n');
				},
			},
		});
		try {
			const response = await new UnixSocketTransport(path).sendRequest({Query: {method: 'query:core.status'}});
			expect(response).toEqual({json: {ok: true}});
			expect(JSON.parse(requests[0]!)).toEqual({Query: {method: 'query:core.status'}});
		} finally {
			server.stop(true);
		}
	});

	it('rejects a response line that is not JSON', async () => {
		const path = socketPath();
		const server = Bun.listen({
			unix: path,
			socket: {
				data(socket) {
					socket.write('not json\n');
				},
			},
		});
		try {
			await expect(new UnixSocketTransport(path).sendRequest({})).rejects.toThrow();
		} finally {
			server.stop(true);
		}
	});

	it('rejects when the daemon closes before a full line', async () => {
		const path = socketPath();
		const server = Bun.listen({
			unix: path,
			socket: {
				data(socket) {
					socket.write('{"partial"');
					socket.end();
				},
			},
		});
		try {
			await expect(new UnixSocketTransport(path).sendRequest({})).rejects.toThrow(
				'Connection closed without complete response',
			);
		} finally {
			server.stop(true);
		}
	});

	it('forwards events and log messages from a subscription', async () => {
		const path = socketPath();
		const subscriptions: unknown[] = [];
		const server = Bun.listen({
			unix: path,
			socket: {
				data(socket, data) {
					subscriptions.push(JSON.parse(new TextDecoder().decode(data)));
					socket.write('"Subscribed"\n');
					socket.write(`${JSON.stringify({Event: {CoreStarted: null}})}\n\n`);
					socket.write(`${JSON.stringify({LogMessage: {line: 'hi'}})}\n`);
				},
			},
		});
		const warnings: unknown[] = [];
		const originalWarn = console.warn;
		const originalLog = console.log;
		const originalError = console.error;
		console.warn = (...args: unknown[]) => warnings.push(args);
		console.log = () => {};
		console.error = () => {};
		try {
			const received: unknown[] = [];
			const unsubscribe = await new UnixSocketTransport(path).subscribe((event) => received.push(event), {
				event_types: ['CoreStarted'],
				filter: null,
			});
			await Bun.sleep(50);
			expect(received).toEqual([{CoreStarted: null}, {line: 'hi'}]);
			expect(subscriptions[0]).toEqual({Subscribe: {event_types: ['CoreStarted'], filter: null}});
			unsubscribe();
		} finally {
			console.warn = originalWarn;
			console.log = originalLog;
			console.error = originalError;
			server.stop(true);
		}
		expect(warnings).toEqual([]);
	});

	it('backs WingDriveClient.fromSocket', async () => {
		const path = socketPath();
		const server = Bun.listen({
			unix: path,
			socket: {
				data(socket) {
					socket.write(`${JSON.stringify({json: [{id: 'lib'}]})}\n`);
				},
			},
		});
		try {
			const client = WingDriveClient.fromSocket(path);
			expect(await client.execute('query:libraries.list', {})).toEqual([{id: 'lib'}]);
		} finally {
			server.stop(true);
		}
	});
});

describe('TcpSocketTransport messages', () => {
	it('warns about unexpected lines and logs parse errors without dropping later events', async () => {
		const server = Bun.listen({
			hostname: '127.0.0.1',
			port: 0,
			socket: {
				data(socket) {
					socket.write('{"Other":1}\nnot json\n');
					socket.write(`${JSON.stringify({Event: {CoreShutdown: null}})}\n`);
				},
			},
		});
		const warnings: unknown[] = [];
		const errors: unknown[] = [];
		const originalWarn = console.warn;
		const originalError = console.error;
		const originalLog = console.log;
		console.warn = (...args: unknown[]) => warnings.push(args[0]);
		console.error = (...args: unknown[]) => errors.push(args[0]);
		console.log = () => {};
		try {
			const received: unknown[] = [];
			const unsubscribe = await new TcpSocketTransport(`127.0.0.1:${server.port}`).subscribe((e) => received.push(e));
			await Bun.sleep(50);
			unsubscribe();
			expect(received).toEqual([{CoreShutdown: null}]);
		} finally {
			console.warn = originalWarn;
			console.error = originalError;
			console.log = originalLog;
			server.stop(true);
		}
		expect(warnings).toEqual(['[TcpSocketTransport] Unexpected response:']);
		expect(errors).toEqual(['[TcpSocketTransport] Parse error:']);
	});

	it('rejects a request when the connection fails', async () => {
		const server = Bun.listen({hostname: '127.0.0.1', port: 0, socket: {data() {}}});
		const port = server.port;
		server.stop(true);
		await expect(new TcpSocketTransport(`127.0.0.1:${port}`).sendRequest({})).rejects.toThrow();
	});
});
