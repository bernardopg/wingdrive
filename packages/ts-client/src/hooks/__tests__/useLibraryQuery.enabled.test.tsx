import './setup';
import {describe, expect, it} from 'bun:test';
import {renderHook, waitFor} from '@testing-library/react';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';
import type {ReactNode} from 'react';

import {WingDriveClient} from '../../client';
import type {Event} from '../../generated/types';
import type {Transport} from '../../transport';
import {WingDriveProvider} from '../useClient';
import {useLibraryQueries, useLibraryQuery} from '../useQuery';

class RecordingTransport implements Transport {
	requests: unknown[] = [];

	async sendRequest(request: unknown): Promise<unknown> {
		this.requests.push(request);
		return {json: {entries: []}};
	}

	async subscribe(_callback: (event: Event) => void): Promise<() => void> {
		return () => {};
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
	return {transport, wrapper};
}

describe('useLibraryQuery enabled', () => {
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
