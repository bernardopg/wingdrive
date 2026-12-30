import './setup';
import {describe, expect, it} from 'bun:test';
import {act, renderHook, waitFor} from '@testing-library/react';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';
import type {ReactNode} from 'react';

import {WingDriveClient} from '../../client';
import type {DirectoryListingInput, DirectoryListingOutput, Event, SortDirection} from '../../generated/types';
import type {Transport} from '../../transport';
import {WingDriveProvider} from '../useClient';
import {useLibraryQueries, useLibraryQuery} from '../useQuery';
import {useNormalizedQuery} from '../useNormalizedQuery';

class RecordingTransport implements Transport {
	requests: unknown[] = [];
	listeners = new Set<(event: Event) => void>();

	async sendRequest(request: unknown): Promise<unknown> {
		this.requests.push(request);
		if (typeof request === 'object' && request && 'Query' in request) {
			const query = request.Query as {method: string};
			if (query.method === 'query:files.directory_listing') {
				return {json: {files: [], total_count: 0, has_more: false} satisfies DirectoryListingOutput};
			}
		}
		return {json: {entries: []}};
	}

	async subscribe(callback: (event: Event) => void): Promise<() => void> {
		this.listeners.add(callback);
		return () => {this.listeners.delete(callback);};
	}

	emit(event: Event) {
		for (const listener of this.listeners) listener(event);
	}
}

function setup(libraryId: string | null) {
	const transport = new RecordingTransport();
	const client = new WingDriveClient(transport);
	if (libraryId) client.setCurrentLibrary(libraryId, false);
	const queryClient = new QueryClient({defaultOptions: {queries: {retry: false, gcTime: 0}}});
	const wrapper = ({children}: {children: ReactNode}) => (
		<QueryClientProvider client={queryClient}>
			<WingDriveProvider client={client}>{children}</WingDriveProvider>
		</QueryClientProvider>
	);
	return {client, transport, wrapper};
}

describe('useLibraryQuery enabled', () => {
	it('starts already mounted job queries on the first selection and clears them on logout', async () => {
		const {client, transport, wrapper} = setup(null);
		const {result} = renderHook(() => ({
			list: useLibraryQuery({type: 'jobs.list', input: {status: null}}),
			group: useLibraryQueries('jobs.list', [{status: 'running'}]),
		}), {wrapper});
		expect(transport.requests).toHaveLength(0);
		act(() => client.setCurrentLibrary('first'));
		await waitFor(() => expect(result.current.list.isSuccess && result.current.group[0].isSuccess).toBe(true));
		expect(transport.requests).toHaveLength(2);
		act(() => client.setCurrentLibrary('second', false));
		await waitFor(() => expect(transport.requests).toHaveLength(4));
		expect(transport.requests[3]).toMatchObject({Query: {library_id: 'second'}});
		act(() => client.clearCurrentLibrary());
		expect(result.current.list.data).toBeUndefined();
		expect(result.current.group[0].data).toBeUndefined();
	});

	it('stays idle without a library even when the caller passes enabled: true', async () => {
		const {transport, wrapper} = setup(null);
		const {result} = renderHook(() => useLibraryQuery({type: 'jobs.list', input: {status: null}}, {enabled: true}), {
			wrapper,
		});
		await new Promise((r) => setTimeout(r, 20));
		expect(result.current.fetchStatus).toBe('idle');
		expect(result.current.isError).toBe(false);
		expect(transport.requests).toEqual([]);
	});

	it('respects enabled: false with a library', async () => {
		const {transport, wrapper} = setup('lib');
		const {result} = renderHook(() => useLibraryQuery({type: 'jobs.list', input: {status: null}}, {enabled: false}), {
			wrapper,
		});
		await new Promise((r) => setTimeout(r, 20));
		expect(result.current.fetchStatus).toBe('idle');
		expect(transport.requests).toEqual([]);
	});
});

describe('useLibraryQueries', () => {
	it('runs one query per input with the current library', async () => {
		const {transport, wrapper} = setup('lib');
		const {result} = renderHook(
			() =>
				useLibraryQueries('jobs.list', [{status: null}, {status: 'running'}]),
			{wrapper},
		);
		await waitFor(() => expect(result.current.every((q) => q.isSuccess)).toBe(true));
		expect(transport.requests).toHaveLength(2);
		expect(transport.requests[0]).toMatchObject({Query: {method: 'query:jobs.list', library_id: 'lib'}});
	});

	it('runs nothing without a library', async () => {
		const {transport, wrapper} = setup(null);
		const {result} = renderHook(() => useLibraryQueries('jobs.list', [{status: null}], {enabled: true}), {wrapper});
		await new Promise((r) => setTimeout(r, 20));
		expect(result.current[0]!.fetchStatus).toBe('idle');
		expect(transport.requests).toEqual([]);
	});
});

describe('useNormalizedQuery', () => {
	const path = {Physical: {device_slug: 'workstation', path: '/photos'}} satisfies DirectoryListingInput['path'];
	const useListing = (sort_direction: SortDirection, inputPath = path) => useNormalizedQuery<DirectoryListingInput, DirectoryListingOutput>({
		query: 'files.directory_listing',
		input: {path: inputPath, include_hidden: false, limit: null, folders_first: true, sort_by: 'name', sort_direction},
		resourceType: 'file',
		pathScope: inputPath
	});

	it('updates the current listing when sort changes without replacing its subscription', async () => {
		const {transport, wrapper} = setup('lib');
		const {result, rerender, unmount} = renderHook(({direction}) => useListing(direction), {
			wrapper,
			initialProps: {direction: 'Asc' as SortDirection}
		});
		await waitFor(() => expect(result.current.isSuccess).toBe(true));
		// One for the listing, and the one of the provider for lost events.
		expect(transport.listeners.size).toBe(2);
		const subscribed = [...transport.listeners];
		rerender({direction: 'Desc'});
		await waitFor(() => expect(transport.requests).toHaveLength(2));
		await waitFor(() => expect(result.current.isSuccess).toBe(true));
		expect([...transport.listeners]).toEqual(subscribed);
		expect(result.current.data?.files).toEqual([]);

		await act(async () => transport.emit({
			ResourceChanged: {
				resource_type: 'file',
				resource: {id: 'new-photo', wing_path: {Physical: {...path.Physical, path: '/photos/new.jpg'}}}
			}
		}));
		await waitFor(() => expect(result.current.data?.files.map(file => file.id)).toEqual(['new-photo']));
		unmount();
		expect(transport.listeners.size).toBe(0);
	});
});
