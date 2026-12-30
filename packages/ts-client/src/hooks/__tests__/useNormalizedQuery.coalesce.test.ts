import './setup';
import {waitFor} from '@testing-library/react';
import {QueryClient, QueryObserver} from '@tanstack/react-query';
import {describe, expect, it} from 'bun:test';
import {handleResourceEvent, scheduleCoalescedRefetch} from '../useNormalizedQuery';

function wait(ms: number) {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

describe('scheduleCoalescedRefetch', () => {
	it('refetches a listing once for a burst of change events', async () => {
		const queryClient = new QueryClient();
		const queryKey = ['query:files.directory_listing', 'library-id', {path: '/a'}];
		let fetches = 0;
		const observer = new QueryObserver(queryClient, {
			queryKey,
			queryFn: async () => {
				fetches += 1;
				await wait(30);
				return {files: [], fetch: fetches};
			}
		});
		const unsubscribe = observer.subscribe(() => {});
		await wait(50);
		expect(fetches).toBe(1);

		for (let i = 0; i < 200; i++) {
			scheduleCoalescedRefetch(queryClient, queryKey, 10);
		}
		expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(true);
		await wait(100);

		expect(fetches).toBe(2);
		unsubscribe();
	});

	it('fetches again after a fetch that was running when the event arrived', async () => {
		const queryClient = new QueryClient();
		const queryKey = ['query:files.directory_listing', 'library-id', {path: '/b'}];
		let fetches = 0;
		const observer = new QueryObserver(queryClient, {
			queryKey,
			queryFn: async () => {
				fetches += 1;
				await wait(40);
				return {files: []};
			}
		});
		const unsubscribe = observer.subscribe(() => {});
		// The first fetch is still running when the event arrives.
		await wait(5);
		scheduleCoalescedRefetch(queryClient, queryKey, 10);
		await wait(150);

		expect(fetches).toBe(2);
		expect(queryClient.getQueryState(queryKey)?.isInvalidated).toBe(false);
		unsubscribe();
	});

	it('leaves out a query that was dropped and built again, which has read everything', async () => {
		const queryClient = new QueryClient();
		const queryKey = ['query:files.directory_listing', 'library-id', {path: '/c'}];
		let fetches = 0;
		const open = () => new QueryObserver(queryClient, {queryKey, queryFn: async () => ++fetches}).subscribe(() => {});
		let close = open();
		await wait(5);
		scheduleCoalescedRefetch(queryClient, queryKey, 20);
		close();
		queryClient.clear();
		close = open();
		await wait(60);
		expect(fetches).toBe(2);

		// Another event during that delay still counts.
		scheduleCoalescedRefetch(queryClient, queryKey, 20);
		close();
		queryClient.clear();
		close = open();
		await wait(5);
		scheduleCoalescedRefetch(queryClient, queryKey, 20);
		await wait(60);
		expect(fetches).toBe(4);
		close();
	});
});

describe('Refresh', () => {
	it('fetches each active query once, however many subscriptions got the event', async () => {
		const queryClient = new QueryClient();
		const fetches = {listing: 0, devices: 0};
		const observe = (name: keyof typeof fetches) =>
			new QueryObserver(queryClient, {
				queryKey: [name],
				queryFn: async () => ++fetches[name]
			}).subscribe(() => {});
		const stop = [observe('listing'), observe('devices')];
		queryClient.setQueryData(['closed'], []);
		await waitFor(() => expect(fetches).toEqual({listing: 1, devices: 1}), {timeout: 2000});

		const options = {query: 'files.directory_listing', input: {}, resourceType: 'file'};
		for (let i = 0; i < 30; i++) handleResourceEvent('Refresh', options, ['listing'], queryClient);
		expect(queryClient.getQueryState(['closed'])?.isInvalidated).toBe(true);
		await waitFor(() => expect(fetches).toEqual({listing: 2, devices: 2}), {timeout: 2000});

		handleResourceEvent('Refresh', options, ['listing'], queryClient);
		await waitFor(() => expect(fetches).toEqual({listing: 3, devices: 3}), {timeout: 2000});
		for (const unsubscribe of stop) unsubscribe();
	});
});
