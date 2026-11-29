import {describe, expect, it, mock} from 'bun:test';

import {WingDriveClient} from '../client';
import type {Event} from '../generated/types';
import type {Transport} from '../transport';

class QueueTransport implements Transport {
	constructor(private responses: unknown[]) {}
	requests: unknown[] = [];
	listeners: Array<(event: Event) => void> = [];

	async sendRequest(request: unknown): Promise<unknown> {
		this.requests.push(request);
		return this.responses.shift();
	}

	async subscribe(callback: (event: Event) => void): Promise<() => void> {
		this.listeners.push(callback);
		return () => {
			this.listeners = this.listeners.filter((l) => l !== callback);
		};
	}
}

describe('WingDriveClient events', () => {
	it('runs once listeners a single time and stops calling removed listeners', () => {
		const client = new WingDriveClient(new QueueTransport([]));
		const once = mock((_: string) => {});
		const always = mock((_: string) => {});
		client.once('library-changed', once);
		client.on('library-changed', always);
		client.setCurrentLibrary('a');
		client.setCurrentLibrary('b');
		client.off('library-changed', always);
		client.setCurrentLibrary('c');
		// Removing from an event nobody listens to is harmless.
		client.off('never', always);
		expect(once.mock.calls).toEqual([['a']]);
		expect(always.mock.calls).toEqual([['a'], ['b']]);
	});

	it('changes the library silently when asked and clears it', () => {
		const client = new WingDriveClient(new QueueTransport([]));
		const listener = mock(() => {});
		client.on('library-changed', listener);
		client.setCurrentLibrary('lib', false);
		expect(client.getCurrentLibraryId()).toBe('lib');
		expect(listener).not.toHaveBeenCalled();
		client.clearCurrentLibrary();
		expect(client.getCurrentLibraryId()).toBeNull();
	});

	it('returns no library info without a current library', async () => {
		const transport = new QueueTransport([]);
		const client = new WingDriveClient(transport);
		expect(await client.getCurrentLibraryInfo()).toBeNull();
		expect(transport.requests).toEqual([]);
	});

	it('reads JsonOk responses and forwards raw subscriptions', async () => {
		const transport = new QueueTransport([{JsonOk: {version: '3'}}]);
		const client = new WingDriveClient(transport);
		expect(await client.execute('query:core.status', {})).toEqual({version: '3'});

		const received: Event[] = [];
		const unsubscribe = await client.subscribe((e) => received.push(e));
		const event = 'CoreStarted' as unknown as Event;
		transport.listeners[0]!(event);
		expect(received).toEqual([event]);
		unsubscribe();
		expect(transport.listeners).toHaveLength(0);

		// A subscription without a callback still opens the stream.
		await client.subscribe();
		transport.listeners[0]!(event);
	});

	it('reports subscription stats', () => {
		const client = new WingDriveClient(new QueueTransport([]));
		expect(client.getSubscriptionStats()).toBeTruthy();
	});
});

describe('WingDriveClient factories', () => {
	it('builds a Tauri client that sends requests through invoke', async () => {
		const invoke = mock(async (cmd: string, args?: unknown) => ({json: {cmd, args}}));
		const listen = mock(async () => () => {});
		const client = WingDriveClient.fromTauri(invoke, listen);
		const result = await client.execute('action:files.copy.input', {sources: []});
		expect(invoke).toHaveBeenCalledTimes(1);
		expect(result).toMatchObject({cmd: 'daemon_request'});
	});

	it('builds a TCP client', () => {
		expect(WingDriveClient.fromTcpSocket('127.0.0.1:6969')).toBeInstanceOf(WingDriveClient);
	});
});
