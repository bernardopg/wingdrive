import {afterEach, describe, expect, it} from 'bun:test';

import {HttpTransport} from '../transport';

class MockEventSource {
	static readonly CLOSED = 2;
	static instances: MockEventSource[] = [];
	url: string;
	readyState = 1;
	onmessage: ((e: {data: string}) => void) | null = null;
	onerror: ((e: unknown) => void) | null = null;
	closed = false;

	constructor(url: string) {
		this.url = url;
		MockEventSource.instances.push(this);
	}

	emit(data: unknown) {
		this.onmessage?.({data: JSON.stringify(data)});
	}

	/** A network error: the browser reconnects this source by itself. */
	drop() {
		this.readyState = 0;
		this.onerror?.({});
	}

	/** A reply other than 200: the browser gives this source up. */
	refuse() {
		this.readyState = MockEventSource.CLOSED;
		this.onerror?.({});
	}

	emitRaw(data: string) {
		this.onmessage?.({data});
	}

	close() {
		this.closed = true;
		this.readyState = MockEventSource.CLOSED;
	}
}

const originalFetch = globalThis.fetch;
const originalEventSource = (globalThis as any).EventSource;
const originalSetTimeout = globalThis.setTimeout;
const originalClearTimeout = globalThis.clearTimeout;

afterEach(() => {
	globalThis.fetch = originalFetch;
	globalThis.setTimeout = originalSetTimeout;
	globalThis.clearTimeout = originalClearTimeout;
	(globalThis as any).EventSource = originalEventSource;
	MockEventSource.instances = [];
});

describe('HttpTransport', () => {
	it('posts RPC requests to /rpc and returns JSON', async () => {
		const calls: any[] = [];
		globalThis.fetch = async (url: any, init?: any) => {
			calls.push({url, init});
			return new Response(JSON.stringify({json: {ok: true}}), {status: 200});
		};

		const transport = new HttpTransport('http://localhost:8080/');
		const result = await transport.sendRequest({Query: {method: 'q'}});

		expect(result).toEqual({json: {ok: true}});
		expect(calls[0].url).toBe('http://localhost:8080/rpc');
		expect(calls[0].init.method).toBe('POST');
		expect(calls[0].init.headers).toEqual({'Content-Type': 'application/json'});
	});

	it('throws a descriptive error for non-ok responses', async () => {
		globalThis.fetch = async () =>
			new Response('bad', {status: 500, statusText: 'Internal Server Error'});

		const transport = new HttpTransport('http://localhost:8080');
		await expect(transport.sendRequest({})).rejects.toThrow(
			'RPC 500 Internal Server Error: bad',
		);
	});

	/** The stream of a transport under test, with the lists of subscriptions wing-server got. */
	function server(answer: () => Response = () => new Response(null, {status: 204})) {
		(globalThis as any).EventSource = MockEventSource;
		const lists: {url: string; ids: number[]; subscriptions: any[]}[] = [];
		globalThis.fetch = (async (url: any, init?: any) => {
			const subscriptions = JSON.parse(init.body);
			lists.push({url, ids: subscriptions.map((s: any) => s.id), subscriptions});
			return answer();
		}) as typeof fetch;
		return lists;
	}
	const settled = () => new Promise((resolve) => originalSetTimeout(resolve, 0));
	/** Holds the timers of the transport: the waits it asked for, and a way to end the next one. */
	function clock() {
		const waits: number[] = [];
		const timers = new Map<number, () => void>();
		globalThis.setTimeout = ((run: () => void, ms: number) => {
			timers.set(waits.push(ms), run);
			return waits.length;
		}) as unknown as typeof setTimeout;
		globalThis.clearTimeout = ((id: number) => void timers.delete(id)) as typeof clearTimeout;
		return {
			waits,
			pending: () => timers.size,
			next: async () => {
				const [id, run] = [...timers][0] ?? [];
				if (id === undefined || !run) throw new Error('no timer is set');
				timers.delete(id);
				run();
				await settled();
			}
		};
	}
	const newest = () => only(MockEventSource.instances.at(-1));
	const only = (source: MockEventSource | undefined) => {
		if (!source) throw new Error('no stream was opened');
		return source;
	};

	it('sends each filter to the server and gives an event only to the subscriptions it names', async () => {
		const lists = server();
		const transport = new HttpTransport('http://localhost:8080');
		const files: any[] = [];
		const jobs: any[] = [];
		const filter = {
			resource_type: 'file',
			path_scope: {Physical: {device_slug: 'laptop', path: '/photos'}},
			include_descendants: true
		};
		await transport.subscribe((e) => files.push(e), {event_types: ['ResourceChanged'], filter});
		await transport.subscribe((e) => jobs.push(e), {event_types: ['JobCompleted']});

		expect(MockEventSource.instances).toHaveLength(1);
		const source = only(MockEventSource.instances[0]);
		expect(source.url).toBe('http://localhost:8080/events/stream');
		await settled();
		expect(lists).toEqual([]);

		source.emit({Stream: {id: 'stream-1'}});
		await settled();
		expect(lists).toHaveLength(1);
		expect(lists[0]?.url).toBe('http://localhost:8080/events/stream/stream-1');
		expect(lists[0]?.subscriptions).toEqual([
			{id: 1, event_types: ['ResourceChanged'], filter},
			{id: 2, event_types: ['JobCompleted'], filter: null}
		]);

		source.emit({SubscriptionEvent: {subscriptions: [1], event: {ResourceChanged: 'a'}}});
		source.emit({SubscriptionEvent: {subscriptions: [1, 2], event: 'Refresh'}});
		source.emit({SubscriptionEvent: {subscriptions: [9], event: 'CoreStarted'}});
		source.emit({Unknown: true});
		source.emitRaw('not json');
		expect(files).toEqual([{ResourceChanged: 'a'}, 'Refresh']);
		expect(jobs).toEqual(['Refresh']);
	});

	it('sends one list for a turn that swaps subscriptions and closes the stream with the last one', async () => {
		const lists = server();
		const transport = new HttpTransport();
		const first = await transport.subscribe(() => {});
		const source = only(MockEventSource.instances[0]);
		source.emit({Stream: {id: 's'}});
		await settled();

		const second = transport.subscribe(() => {});
		const third = transport.subscribe(() => {});
		first();
		first();
		await settled();
		expect(lists.map(({ids}) => ids)).toEqual([[1], [2, 3]]);
		expect(lists[1]?.subscriptions[0].event_types).toContain('LibraryCreated');

		(await second)();
		expect(source.closed).toBe(false);
		(await third)();
		expect(source.closed).toBe(true);
		await settled();
		expect(lists.map(({ids}) => ids)).toEqual([[1], [2, 3], [3]]);

		await transport.subscribe(() => {});
		expect(MockEventSource.instances).toHaveLength(2);
	});

	it('registers every subscription again when the stream reconnects', async () => {
		const lists = server();
		const transport = new HttpTransport();
		await transport.subscribe(() => {});
		const source = only(MockEventSource.instances[0]);
		source.emit({Stream: {id: 'before'}});
		await settled();
		source.drop();
		// Made while there is no stream: the next one gets it.
		await transport.subscribe(() => {});
		await settled();
		expect(lists).toHaveLength(1);
		source.emit({Stream: {id: 'after'}});
		await settled();
		expect(lists.map(({url, ids}) => [url, ids])).toEqual([
			['/events/stream/before', [1]],
			['/events/stream/after', [1, 2]]
		]);
	});

	it('sends the list again when the server did not take it', async () => {
		const answers = [new Response('no', {status: 503}), new Response(null, {status: 204})];
		const lists = server(() => answers.shift() ?? new Response(null, {status: 204}));
		const transport = new HttpTransport();
		const stop = await transport.subscribe(() => {});
		only(MockEventSource.instances[0]).emit({Stream: {id: 's'}});
		const deadline = Date.now() + 5_000;
		while (lists.length < 2 && Date.now() < deadline) await settled();
		expect(lists.map(({ids}) => ids)).toEqual([[1], [1]]);
		stop();
	});

	it('opens a new stream after a refusal, waits longer each time, and registers everything again', async () => {
		const lists = server();
		const time = clock();
		const transport = new HttpTransport();
		await transport.subscribe(() => {});
		await transport.subscribe(() => {});
		newest().emit({Stream: {id: 'first'}});
		await settled();

		// A proxy answers 502 while wing-server restarts.
		for (let i = 0; i < 7; i++) {
			newest().refuse();
			// A view that opens meanwhile waits for the same stream.
			if (i === 0) await transport.subscribe(() => {});
			expect(MockEventSource.instances).toHaveLength(i + 1);
			expect(time.pending()).toBe(1);
			await time.next();
			expect(MockEventSource.instances).toHaveLength(i + 2);
		}
		expect(time.waits).toEqual([500, 1_000, 2_000, 4_000, 8_000, 15_000, 15_000]);

		newest().emit({Stream: {id: 'second'}});
		await settled();
		expect(lists.map(({url, ids}) => [url, ids])).toEqual([
			['/events/stream/first', [1, 2]],
			['/events/stream/second', [1, 2, 3]]
		]);
		// The stream worked, so the next refusal starts with the short wait.
		newest().refuse();
		expect(time.waits.at(-1)).toBe(500);
	});

	it('leaves a source that reconnects by itself alone', async () => {
		server();
		const time = clock();
		await new HttpTransport().subscribe(() => {});
		newest().drop();
		expect(time.pending()).toBe(0);
		expect(MockEventSource.instances).toHaveLength(1);
	});

	it('opens no new stream after the last subscriber left', async () => {
		server();
		const time = clock();
		const transport = new HttpTransport();
		const stop = await transport.subscribe(() => {});
		const refused = newest();
		refused.refuse();
		expect(time.pending()).toBe(1);
		stop();
		expect(time.pending()).toBe(0);
		expect(MockEventSource.instances).toHaveLength(1);

		// The next subscriber starts afresh, and a late word of the old source changes nothing.
		await transport.subscribe(() => {});
		expect(MockEventSource.instances).toHaveLength(2);
		refused.refuse();
		expect(time.pending()).toBe(0);
		newest().refuse();
		expect(time.waits).toEqual([500, 500]);
	});

	it('tells the subscribers that asked for it to refresh, once per gap', async () => {
		const answers: Response[] = [];
		const lists = server(() => answers.shift() ?? new Response(null, {status: 204}));
		const time = clock();
		const transport = new HttpTransport();
		const listing: any[] = [];
		const jobs: any[] = [];
		await transport.subscribe((e) => listing.push(e), {event_types: ['ResourceChanged', 'Refresh']});
		await transport.subscribe((e) => jobs.push(e), {event_types: ['JobCompleted']});
		const name = async (id: string) => {
			newest().emit({Stream: {id}});
			await settled();
		};
		await name('first');
		expect(listing).toEqual([]);

		// The browser reconnected.
		newest().drop();
		await settled();
		expect(listing).toEqual([]);
		await name('second');
		expect(listing).toEqual(['Refresh']);

		// The transport reconnected, and the server took the list on the second try only.
		newest().refuse();
		await time.next();
		answers.push(new Response('no', {status: 503}));
		await name('third');
		expect(listing).toEqual(['Refresh']);
		await time.next();
		expect(listing).toEqual(['Refresh', 'Refresh']);

		// A new list on a stream that never broke is no gap.
		await transport.subscribe(() => {});
		await settled();
		expect(lists.at(-1)?.ids).toEqual([1, 2, 3]);
		expect(listing).toEqual(['Refresh', 'Refresh']);
		expect(jobs).toEqual([]);
	});

	it('keeps delivering when a subscriber throws', async () => {
		server();
		const transport = new HttpTransport();
		const seen: any[] = [];
		await transport.subscribe(() => {
			throw new Error('broken subscriber');
		});
		await transport.subscribe((e) => seen.push(e));
		only(MockEventSource.instances[0]).emit({
			SubscriptionEvent: {subscriptions: [1, 2], event: 'CoreStarted'}
		});
		expect(seen).toEqual(['CoreStarted']);
	});
});
