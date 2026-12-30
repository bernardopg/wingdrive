import './setup';
import {describe, expect, it} from 'bun:test';
import {act, renderHook, waitFor} from '@testing-library/react';
import {QueryClient, QueryClientProvider, useQuery} from '@tanstack/react-query';
import type {ReactNode} from 'react';

import {queryClient, WingDriveProvider, useWingDriveClient} from '../useClient';

function wrapper(client: any) {
	const qc = new QueryClient({defaultOptions: {queries: {retry: false}}});
	return ({children}: {children: ReactNode}) => (
		<QueryClientProvider client={qc}>
			<WingDriveProvider client={client}>{children}</WingDriveProvider>
		</QueryClientProvider>
	);
}

describe('useWingDriveClient', () => {
	it('returns the client from context', () => {
		const client = {getCurrentLibraryId: () => null, subscribeFiltered: async () => () => {}} as any;
		const {result} = renderHook(() => useWingDriveClient(), {wrapper: wrapper(client)});
		expect(result.current).toBe(client);
	});

	it('throws when used outside provider', () => {
		expect(() => renderHook(() => useWingDriveClient())).toThrow(
			'useWingDriveClient must be used within WingDriveProvider',
		);
	});

	it('reads the queries on the screen again when events were lost, once for several losses', async () => {
		let lost: (() => void) | undefined;
		const filters: unknown[] = [];
		const client = {
			subscribeFiltered: async (filter: unknown, callback: () => void) => {
				filters.push(filter);
				lost = callback;
				return () => (lost = undefined);
			},
		} as any;
		let reads = 0;
		queryClient.setQueryData(['off screen'], 'old');
		const {result, unmount} = renderHook(() => useQuery({queryKey: ['on screen'], queryFn: async () => ++reads}), {
			wrapper: wrapper(client),
		});
		await waitFor(() => expect(result.current.data).toBe(1));
		expect(filters).toEqual([{event_types: ['Refresh']}]);

		act(() => {
			lost!();
			lost!();
		});
		// It is read when somebody looks at it.
		expect(queryClient.getQueryState(['off screen'])?.isInvalidated).toBe(true);
		await waitFor(() => expect(result.current.data).toBe(2), {timeout: 3000});
		unmount();
		expect(lost).toBeUndefined();
		queryClient.clear();
	});
});
