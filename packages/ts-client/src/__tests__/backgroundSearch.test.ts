import {expect, test} from 'bun:test';
import {backgroundSearch} from '../backgroundSearch';
import {WingDriveClient} from '../client';
import type {FileSearchInput} from '../generated/types';

const input: FileSearchInput = {
	query: 'ledger',
	mode: 'Normal',
	scope: 'Library',
	filters: {},
	sort: {field: 'Relevance', direction: 'Desc'},
	pagination: {limit: 50, offset: 0}
};

function fixture(...responses: unknown[]) {
	const requests: unknown[] = [];
	const client = new WingDriveClient({
		async sendRequest(request: unknown) {
			requests.push(request);
			const response = await responses.shift();
			if (response instanceof Error) throw response;
			return {JsonOk: response};
		},
		async subscribe() {
			return () => {};
		}
	});
	client.setCurrentLibrary('a');
	return {requests, client};
}

test('publishes a preview once and replaces it with the ordered page', async () => {
	const preview = {revision: 2, phase: 'Preview', output: {total_found: 16}};
	const {client, requests} = fixture({query_id: 'id'}, preview, preview, {
		revision: 3,
		phase: 'Complete',
		output: {total_found: 42}
	});
	const seen: number[] = [];
	const result = await backgroundSearch(
		client,
		'a',
		input,
		new AbortController().signal,
		(page) => seen.push(page.total_found)
	);
	expect(seen).toEqual([16]);
	expect(result.total_found).toBe(42);
	expect(requests[2]).toMatchObject({
		Query: {payload: {query_id: 'id', after: 2}}
	});
});

test('cancels on the original library when the receipt arrives after unmount', async () => {
	const {client, requests} = fixture({query_id: 'abandoned'}, true);
	const controller = new AbortController();
	const result = backgroundSearch(
		client,
		'a',
		input,
		controller.signal,
		() => {}
	);
	client.setCurrentLibrary('b');
	controller.abort();
	await expect(result).rejects.toThrow();
	expect(requests[1]).toMatchObject({
		Action: {
			method: 'action:search.cancel.input',
			library_id: 'a',
			payload: {query_id: 'abandoned'}
		}
	});
});

test('an abort during a read suppresses stale previews', async () => {
	const deferred = Promise.withResolvers<unknown>();
	const {client, requests} = fixture(
		{query_id: 'old'},
		deferred.promise,
		true
	);
	const controller = new AbortController();
	let previews = 0;
	const result = backgroundSearch(
		client,
		'a',
		input,
		controller.signal,
		() => previews++
	);
	await Bun.sleep(0);
	controller.abort();
	deferred.resolve({phase: 'Preview', output: {}, revision: 2});
	await expect(result).rejects.toThrow();
	expect(previews).toBe(0);
	expect(requests[2]).toMatchObject({
		Action: {method: 'action:search.cancel.input'}
	});
});

test('only an unknown start method falls back to direct search', async () => {
	const old = fixture(
		new Error('Unknown method: action:search.start.input'),
		{total_found: 2}
	);
	const result = await backgroundSearch(
		old.client,
		'a',
		input,
		new AbortController().signal,
		() => {}
	);
	expect(result.total_found).toBe(2);
	expect(old.requests[1]).toMatchObject({
		Query: {method: 'query:search.files', payload: input}
	});
	const denied = fixture(new Error('Denied'));
	await expect(
		backgroundSearch(
			denied.client,
			'a',
			input,
			new AbortController().signal,
			() => {}
		)
	).rejects.toThrow('Denied');
	expect(denied.requests.length).toBe(1);
});

test('a cancelled legacy query cannot publish late results', async () => {
	const deferred = Promise.withResolvers<unknown>();
	const {client, requests} = fixture(
		new Error('Unknown method: action:search.start.input'),
		deferred.promise
	);
	const controller = new AbortController();
	const result = backgroundSearch(client, 'a', input, controller.signal, () => {});
	await Bun.sleep(0);
	expect(requests).toHaveLength(2);
	controller.abort();
	deferred.resolve({total_found: 2});
	await expect(result).rejects.toThrow();
});
