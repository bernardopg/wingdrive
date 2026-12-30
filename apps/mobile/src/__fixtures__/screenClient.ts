/// <reference types="bun" />

import { act } from "react";
import { beforeEach, mock } from "bun:test";
import { registerScreen } from "./screenTest";
import { registerNativeModule } from "./nativeModule";
import { resetFileSystem } from "./fileSystem";
import type { UseJobsOptions, UseJobsReturn, UseSearchFilesOptions, UseSearchFilesReturn } from "@wingdrive/ts-client";
import type { Event } from "@wingdrive/ts-client/generated/types";

export const queries = new Map<string, { data?: unknown; isLoading?: boolean; isPending?: boolean; isError?: boolean; isSuccess?: boolean; isFetching?: boolean; isRefetching?: boolean; error?: Error }>();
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
export const refetch = mock<() => void | Promise<void>>();
/** One function per query, as the real hook has. It gives what the query says when the read ends. */
const readers = new Map<string, () => Promise<unknown>>();
const result = (method: string) => ({
	...queries.get(method),
	refetch: readers.getOrInsertComputed(method, () => async () => {
		await refetch();
		return { ...queries.get(method) };
	}),
});
export const query = mock((method: string, _input: unknown, _options?: unknown) => result(method));
export const queryNormalized = mock(({ query: method }: { query: string }) => result(method));
export const unsubscribe = mock(() => {});
export const subscribeFiltered = mock(async (_filter: unknown, _listener: (event: Event) => void) => unsubscribe);
export let currentLibraryId: string | null = null;
export const setCurrentLibrary = mock((id: string | null) => {
	currentLibraryId = id;
	for (const listener of libraryListeners) listener();
});
const libraryListeners = new Set<() => void>();
export const removeLibraryListener = mock((listener: () => void) => libraryListeners.delete(listener));
export const coreQuery = mock<(method: string, input: unknown) => Promise<unknown>>();
export const libraryQuery = mock<(method: string, input: unknown) => Promise<unknown>>();
export const coreAction = mock<(method: string, input: unknown) => Promise<unknown>>();
export const libraryAction = mock<(method: string, input: unknown) => Promise<unknown>>();
export const execute = mock<(method: string, input: unknown) => Promise<unknown>>();
const client = {
	execute,
	coreQuery,
	libraryQuery,
	coreAction,
	libraryAction,
	subscribeFiltered,
	setCurrentLibrary,
	getCurrentLibraryId: () => currentLibraryId,
	on: (_event: string, listener: () => void) => libraryListeners.add(listener),
	off: (_event: string, listener: () => void) => removeLibraryListener(listener),
};

export const jobControls = {
	pause: mock(async (_id: string) => {}),
	resume: mock(async (_id: string) => {}),
	cancel: mock(async (_id: string) => {}),
};
const defaultJobs = { jobs: [], activeJobCount: 0, hasRunningJobs: false, ...jobControls };
export const jobsData: Partial<UseJobsReturn> = {};
export const jobsHook = mock((_options: UseJobsOptions) => ({ ...defaultJobs, ...jobsData }));
export const searchData: Partial<UseSearchFilesReturn> = {};
export const searchHook = mock((_options: UseSearchFilesOptions) => ({ files: [], ...searchData }));

const sharedClient = await import("@wingdrive/ts-client");
mock.module("@wingdrive/ts-client", () => ({
	...sharedClient,
	useJobs: jobsHook,
	useSearchFiles: searchHook,
}));

const actualUseClient = await import("../client/hooks/useClient");
mock.module("../client/hooks/useClient", () => ({ ...actualUseClient, useWingDriveClient: () => client }));

type MutationCallbacks = Partial<Record<"onSuccess" | "onError" | "onSettled", (...args: unknown[]) => unknown>>;
const actionCallbacks = new Map<string, MutationCallbacks>();
export function settleAction(method: string, result: unknown, error: Error | null = null) {
	return act(async () => {
		const call = mutate.mock.calls.findLast(([calledMethod]) => calledMethod === method);
		if (!call) throw new Error(`Action not called: ${method}`);
		const [, input, options] = call;
		const hook = actionCallbacks.get(method);
		const local = options as MutationCallbacks | undefined;
		if (error) {
			await hook?.onError?.(error, input);
			await local?.onError?.(error, input);
		} else {
			await hook?.onSuccess?.(result, input);
			await local?.onSuccess?.(result, input);
		}
		await hook?.onSettled?.(result, error, input);
		await local?.onSettled?.(result, error, input);
	});
}

const action = (method: string, callbacks?: MutationCallbacks) => {
	if (callbacks) actionCallbacks.set(method, callbacks);
	return {
		...mutations.get(method),
		mutate: (input: unknown, callbacks?: unknown) => mutate(method, input, callbacks),
		mutateAsync: (input: unknown) => mutateAsync(method, input),
		reset: () => reset(method),
	};
};

const actualClient = await import("../client");
// Capture the real hooks before Bun replaces the barrel's re-exports.
export const mobileQueryHooks = { ...await import("../client/hooks/useQuery") };
mock.module("../client", () => ({
	...actualClient,
	useCoreAction: action,
	useLibraryAction: action,
	useCoreQuery: query,
	useLibraryQuery: query,
	useNormalizedQuery: queryNormalized,
	useWingDriveClient: () => client,
}));

export function registerScreenTest() {
	registerScreen();
	registerNativeModule();
	beforeEach(() => {
		resetFileSystem();
		queries.clear();
		actionCallbacks.clear();
		currentLibraryId = null;
		setCurrentLibrary.mockClear();
		removeLibraryListener.mockClear();
		coreQuery.mockReset();
		libraryQuery.mockReset();
		coreAction.mockReset();
		libraryAction.mockReset();
		execute.mockReset();
		for (const method of Object.values(jobControls)) method.mockReset().mockResolvedValue();
		for (const key of Object.keys(jobsData)) Reflect.deleteProperty(jobsData, key);
		for (const key of Object.keys(searchData)) Reflect.deleteProperty(searchData, key);
		jobsHook.mockClear();
		searchHook.mockClear();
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
}
