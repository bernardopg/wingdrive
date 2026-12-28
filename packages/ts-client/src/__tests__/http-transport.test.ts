import {afterEach, describe, expect, it} from 'bun:test';

import {HttpTransport} from '../transport';

class MockEventSource {
	static instances: MockEventSource[] = [];
	url: string;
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

	emitRaw(data: string) {
		this.onmessage?.({data});
	}

	close() {
		this.closed = true;
	}
}

const originalFetch = globalThis.fetch;
const originalEventSource = (globalThis as any).EventSource;

afterEach(() => {
	globalThis.fetch = originalFetch;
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
	const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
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
		source.onerror?.({});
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
