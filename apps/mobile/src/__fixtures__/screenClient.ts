/// <reference types="bun" />

import { beforeEach, mock } from "bun:test";
import type { Event } from "@wingdrive/ts-client/generated/types";

export const queries = new Map<string, { data?: unknown; isLoading?: boolean; error?: Error }>();
export const mutations = new Map<string, {
	data?: unknown;
	error?: Error;
	isError?: boolean;
	isPending?: boolean;
	isSuccess?: boolean;
}>();

export const mutate = mock<(method: string, input: unknown, callbacks?: unknown) => void>();
export const mutateAsync = mock(async (_method: string, _input: unknown): Promise<unknown> => ({}));
export const reset = mock<(method: string) => void>();
export const refetch = mock<() => void>();
export const query = mock((method: string, _input: unknown) => ({
	...queries.get(method),
	refetch,
}));
export const queryNormalized = mock(({ query: method }: { query: string }) => ({
	...queries.get(method),
	refetch,
}));
export const unsubscribe = mock(() => {});
export const subscribeFiltered = mock(async (_filter: unknown, _listener: (event: Event) => void) => unsubscribe);
const client = { subscribeFiltered };

const action = (method: string) => ({
	...mutations.get(method),
	mutate: (input: unknown, callbacks?: unknown) => mutate(method, input, callbacks),
	mutateAsync: (input: unknown) => mutateAsync(method, input),
	reset: () => reset(method),
});

mock.module("../client", () => ({
	useCoreAction: action,
	useLibraryAction: action,
	useCoreQuery: query,
	useLibraryQuery: query,
	useNormalizedQuery: queryNormalized,
	useWingDriveClient: () => client,
}));

beforeEach(() => {
	queries.clear();
	mutations.clear();
	mutate.mockClear();
	mutateAsync.mockReset().mockResolvedValue({});
	reset.mockClear();
	refetch.mockClear();
	query.mockClear();
	queryNormalized.mockClear();
	unsubscribe.mockClear();
	subscribeFiltered.mockClear();
});
