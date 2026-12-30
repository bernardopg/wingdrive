import { afterEach, beforeEach, describe, expect, mock, test } from "bun:test";
import type { Event, LibraryInfo } from "@wingdrive/ts-client/generated/types";
import type { CoreEvent } from "wing-mobile-core";
import { asyncStorage, setStorageAvailable, storage } from "../stores/__fixtures__/asyncStorage";
import { nativeModule, registerNativeModule } from "../__fixtures__/nativeModule";
import type { JsonRpcRequest, JsonRpcResponse } from "./transport";

const listeners = new Set<(event: CoreEvent) => void>();
const messages: (JsonRpcRequest | JsonRpcRequest[])[] = [];
let initializeResult: number;
let respond: (request: JsonRpcRequest | JsonRpcRequest[]) => Promise<string>;

function reply(request: JsonRpcRequest, result: unknown): JsonRpcResponse {
	return { jsonrpc: "2.0", id: request.id, result };
}

mock.module("@react-native-async-storage/async-storage", () => ({ default: asyncStorage }));

const { ReactNativeTransport } = await import("./transport");
const { WingDriveClient } = await import("./WingDriveClient");
const { initializeMobileClient } = await import("./startup");
const { usePreferencesStore } = await import("../stores/preferences");

function emit(event: Event) {
	for (const listener of listeners) listener({ body: JSON.stringify(event) });
}

registerNativeModule();

beforeEach(() => {
	nativeModule.initialize.mockImplementation(async () => initializeResult);
	nativeModule.sendMessage.mockImplementation(async (message) => {
		const request: JsonRpcRequest | JsonRpcRequest[] = JSON.parse(message);
		messages.push(request);
		return respond(request);
	});
	nativeModule.addListener.mockImplementation((listener) => {
		listeners.add(listener);
		return () => listeners.delete(listener);
	});
	nativeModule.shutdown.mockImplementation(() => listeners.clear());
	messages.length = 0;
	initializeResult = 0;
	respond = async (request) => JSON.stringify(
		Array.isArray(request)
			? request.map((item) => reply(item, item.params.input)).reverse()
			: reply(request, request.params.input),
	);
});

afterEach(() => {
	listeners.clear();
});

describe("mobile JSON-RPC transport", () => {
	test("sends a single request as a JSON-RPC object with the supplied library", async () => {
		const transport = new ReactNativeTransport();

		await expect(transport.request("query:jobs.list", {
			input: { status: "running" },
			library_id: "photos",
		})).resolves.toEqual({ status: "running" });
		expect(messages).toEqual([{
			jsonrpc: "2.0",
			id: expect.any(String),
			method: "query:jobs.list",
			params: { input: { status: "running" }, library_id: "photos" },
		}]);
	});

	test("batches concurrent requests and routes reversed responses by ID", async () => {
		const transport = new ReactNativeTransport();

		const a = transport.request("query:jobs.list", { input: "first" });
		const b = transport.request("query:jobs.list", { input: "second" });

		await expect(Promise.all([a, b])).resolves.toEqual(["first", "second"]);
		expect(messages).toHaveLength(1);
		expect(messages[0]).toEqual([
			expect.objectContaining({ id: expect.any(String), params: { input: "first" } }),
			expect.objectContaining({ id: expect.any(String), params: { input: "second" } }),
		]);
	});

	test("isolates one RPC error from a successful response in the same batch", async () => {
		const transport = new ReactNativeTransport();
		respond = async (request) => {
			if (!Array.isArray(request)) throw new Error("Expected a batch");
			const [failed, successful] = request;
			return JSON.stringify([
				reply(successful, "copied"),
				{ jsonrpc: "2.0", id: failed.id, error: { code: -32000, message: "Volume offline" } },
				{ ...reply(failed, "late"), id: "unrelated" },
			]);
		};

		const failed = transport.request("action:files.copy.input", { input: null });
		const successful = transport.request("action:files.copy.input", { input: null });

		const [failure, success] = await Promise.allSettled([failed, successful]);
		expect(failure).toEqual({ status: "rejected", reason: new Error("Volume offline") });
		expect(success).toEqual({ status: "fulfilled", value: "copied" });
	});

	test("rejects every request in a malformed batch and accepts a subsequent request", async () => {
		const transport = new ReactNativeTransport();
		const validResponse = respond;
		respond = async () => "invalid JSON";

		const results = await Promise.allSettled([
			transport.request("query:jobs.list", { input: 1 }),
			transport.request("query:jobs.list", { input: 2 }),
		]);
		expect(results).toEqual([
			{ status: "rejected", reason: new Error("Batch request failed") },
			{ status: "rejected", reason: new Error("Batch request failed") },
		]);

		respond = validResponse;
		await expect(transport.request("query:jobs.list", { input: 3 })).resolves.toBe(3);
	});

	test("settles both queued and in-flight requests when destroyed", async () => {
		const transport = new ReactNativeTransport();
		const entered = Promise.withResolvers<void>();
		const response = Promise.withResolvers<string>();
		respond = async () => {
			entered.resolve();
			return response.promise;
		};
		const inFlight = transport.request("query:jobs.list", { input: null });
		await entered.promise;
		const queued = transport.request("query:jobs.list", { input: null });
		const results = Promise.allSettled([inFlight, queued]);

		transport.destroy();
		response.resolve(JSON.stringify([]));

		await expect(Promise.race([results, Bun.sleep(50).then(() => "still pending")])).resolves.toEqual([
			{ status: "rejected", reason: new Error("Transport destroyed") },
			{ status: "rejected", reason: new Error("Transport destroyed") },
		]);
		expect(messages).toHaveLength(1);
	});

	test("delivers valid event payloads after a malformed payload and stops on unsubscribe", async () => {
		const transport = new ReactNativeTransport();
		const events: Event[] = [];
		const unsubscribe = await transport.subscribe((event) => events.push(event));
		for (const listener of listeners) listener({ body: "invalid JSON" });
		const event = { JobPaused: { job_id: "copy", device_id: "phone" } } satisfies Event;
		emit(event);
		unsubscribe();
		emit("CoreShutdown");

		expect(events).toEqual([event]);
	});
});

describe("mobile client", () => {
	test("reports initialization failure, allows retry and resets when destroyed", async () => {
		const client = new WingDriveClient();
		initializeResult = 7;
		await expect(client.initialize("Moto G7")).rejects.toThrow("error code 7");
		expect(client.isInitialized()).toBe(false);

		initializeResult = 0;
		await client.initialize("Moto G7");
		expect(client.isInitialized()).toBe(true);

		initializeResult = 7;
		await expect(client.initialize()).resolves.toBeUndefined();
		client.destroy();
		expect(client.isInitialized()).toBe(false);
		await expect(client.initialize()).rejects.toThrow("error code 7");
	});

	test("keeps core calls unscoped and applies the current library to library calls", async () => {
		const client = new WingDriveClient();
		const libraries: Pick<LibraryInfo, "id" | "name">[] = [{ id: "photos", name: "Photos" }];
		respond = async (request) => {
			if (Array.isArray(request)) throw new Error("Expected a single request");
			switch (request.method) {
				case "query:libraries.list":
					return JSON.stringify(reply(request, libraries));
				case "action:network.pair.cancel.input":
					return JSON.stringify(reply(request, "cancelled"));
				default:
					return JSON.stringify(reply(request, request.params.library_id));
			}
		};

		await expect(client.libraryQuery("jobs.list")).rejects.toThrow("No library selected");
		await expect(client.libraryAction("files.copy")).rejects.toThrow("No library selected");
		client.setCurrentLibrary("photos");
		await expect(client.coreQuery("libraries.list")).resolves.toEqual(libraries);
		await expect(client.coreAction("network.pair.cancel", { session_id: "session" })).resolves.toBe("cancelled");
		await expect(client.libraryQuery("jobs.list")).resolves.toBe("photos");
		client.setCurrentLibrary("work");
		await expect(client.libraryAction("files.copy")).resolves.toBe("work");
		await expect(client.execute("query:jobs.list", { status: null })).resolves.toBe("work");
		await expect(client.execute("action:files.copy.input", {})).resolves.toBe("work");
		expect(messages.slice(0, 2)).toEqual([
			expect.objectContaining({ method: "query:libraries.list", params: { input: {} } }),
			expect.objectContaining({
				method: "action:network.pair.cancel.input",
				params: { input: { session_id: "session" } },
			}),
		]);
	});

	test("rejects unknown operations before they reach the bridge", async () => {
		const client = new WingDriveClient();
		client.setCurrentLibrary("photos");

		await expect(client.execute("jobs.list", null)).rejects.toThrow("Invalid wire method");
		await expect(client.coreQuery("missing")).rejects.toThrow("Unknown core query");
		await expect(client.coreAction("missing")).rejects.toThrow("Unknown core action");
		await expect(client.libraryQuery("missing")).rejects.toThrow("Unknown library query");
		await expect(client.libraryAction("missing")).rejects.toThrow("Unknown library action");
		expect(messages).toEqual([]);
	});

	test("notifies subscribers when a library is cleared and honors silent changes", () => {
		const client = new WingDriveClient();
		const changes: (string | null)[] = [];
		const record = (libraryId: string | null) => changes.push(libraryId);
		client.on("library-changed", record);
		client.setCurrentLibrary("photos");
		client.setCurrentLibrary("work", false);
		expect(client.getCurrentLibraryId()).toBe("work");
		client.setCurrentLibrary(null);
		client.off("library-changed", record);
		client.setCurrentLibrary("personal");

		expect(changes).toEqual(["photos", null]);
		expect(client.getCurrentLibraryId()).toBe("personal");
	});

	test("supplies unfiltered events to listeners until they unsubscribe", async () => {
		const client = new WingDriveClient();
		const events: Event[] = [];
		const unsubscribe = await client.subscribe((event) => events.push(event));
		const withoutCallback = await client.subscribe();

		emit("CoreStarted");
		unsubscribe();
		emit("CoreShutdown");
		withoutCallback();

		expect(events).toEqual(["CoreStarted"]);
		expect(listeners.size).toBe(0);
	});

	test("shares an event filter across concurrent subscribers and preserves the remaining listener", async () => {
		const client = new WingDriveClient();
		const first: Event[] = [];
		const second: Event[] = [];
		const third: Event[] = [];
		const filter = { event_types: ["JobPaused", "CoreShutdown"] };
		const [removeFirst, removeSecond] = await Promise.all([
			client.subscribeFiltered(filter, (event) => first.push(event)),
			client.subscribeFiltered(filter, (event) => second.push(event)),
		]);
		const removeThird = await client.subscribeFiltered(
			{ include_descendants: false, ...filter },
			(event) => third.push(event),
		);
		expect(client.getSubscriptionStats()).toMatchObject({
			activeSubscriptions: 1,
			subscriptions: [{ refCount: 3, listenerCount: 3 }],
		});

		const paused = { JobPaused: { job_id: "copy", device_id: "phone" } } satisfies Event;
		emit("CoreStarted");
		emit(paused);
		removeFirst();
		removeThird();
		removeFirst();
		emit("CoreShutdown");

		expect(first).toEqual([paused]);
		expect(second).toEqual([paused, "CoreShutdown"]);
		expect(third).toEqual([paused]);
		removeSecond();
		expect(client.getSubscriptionStats().activeSubscriptions).toBe(0);
		expect(listeners.size).toBe(0);
	});

	test("a pending subscription cannot survive client destruction", async () => {
		const client = new WingDriveClient();
		const events: Event[] = [];
		const pending = client.subscribeFiltered({}, (event) => events.push(event));

		client.destroy();
		const remove = await pending;
		emit("CoreStarted");

		expect(events).toEqual([]);
		expect(client.getSubscriptionStats().activeSubscriptions).toBe(0);
		expect(listeners.size).toBe(0);
		remove();
	});

	test("an unsubscribe from before a restart leaves the new subscription active", async () => {
		const client = new WingDriveClient();
		const events: Event[] = [];
		const record = (event: Event) => events.push(event);
		const filter = { event_types: ["CoreStarted"] } as const;
		const staleCleanup = await client.subscribeFiltered(filter, record);
		client.destroy();

		await client.initialize();
		const cleanup = await client.subscribeFiltered(filter, record);
		staleCleanup();
		emit("CoreStarted");

		expect(events).toEqual(["CoreStarted"]);
		cleanup();
		expect(listeners.size).toBe(0);
	});
});

describe("mobile startup", () => {
	const firstLibrary = { id: "photos", name: "Photos" };
	const secondLibrary = { id: "work", name: "Work" };
	let libraries = [firstLibrary, secondLibrary];

	beforeEach(() => {
		setStorageAvailable(true);
		usePreferencesStore.setState(usePreferencesStore.getInitialState(), true);
		storage.clear();
		libraries = [firstLibrary, secondLibrary];
		respond = async (request) => {
			if (Array.isArray(request)) throw new Error("Expected a single request");
			const result = request.method === "query:libraries.list" ? libraries : { preferences: { language: "pt" } };
			return JSON.stringify(reply(request, result));
		};
	});

	test("restores a library that still exists and keeps the sidebar groups", async () => {
		const saved = JSON.stringify({ state: { currentLibraryId: "work", collapsedGroups: ["devices"] } });
		storage.set("wingdrive-sidebar", saved);
		const client = new WingDriveClient();
		const cleanup = await initializeMobileClient(client, "Moto G7");

		expect(client.isInitialized()).toBe(true);
		expect(client.getCurrentLibraryId()).toBe("work");
		expect(storage.get("wingdrive-sidebar")).toBe(saved);
		cleanup();
	});

	test("selects the first library after a previous selection is removed", async () => {
		storage.set("wingdrive-sidebar", JSON.stringify({ state: { currentLibraryId: "deleted" } }));
		const client = new WingDriveClient();
		const cleanup = await initializeMobileClient(client, "Moto G7");

		expect(client.getCurrentLibraryId()).toBe("photos");
		expect(JSON.parse(storage.get("wingdrive-sidebar") ?? "null")).toEqual({
			state: { currentLibraryId: "photos", collapsedGroups: [] },
		});
		cleanup();
	});

	test("recovers from malformed persisted data and selects a usable library", async () => {
		storage.set("wingdrive-sidebar", "{broken");
		const client = new WingDriveClient();
		const cleanup = await initializeMobileClient(client, "Moto G7");

		expect(client.getCurrentLibraryId()).toBe("photos");
		expect(JSON.parse(storage.get("wingdrive-sidebar") ?? "null")).toEqual({
			state: { currentLibraryId: "photos", collapsedGroups: [] },
		});
		cleanup();
	});

	test("leaves the current library empty until a device shares one", async () => {
		libraries = [];
		const client = new WingDriveClient();
		const cleanup = await initializeMobileClient(client, "Moto G7");
		const newLibrary = { id: "incoming", name: "Incoming", path: "/library/incoming" };
		expect(client.getCurrentLibraryId()).toBeNull();

		emit({ LibraryCreated: { ...newLibrary, source: "Manual" } });
		expect(client.getCurrentLibraryId()).toBeNull();

		usePreferencesStore.getState().setAutoSwitchOnSync(false);
		emit({ LibraryCreated: { ...newLibrary, source: "Sync" } });
		expect(client.getCurrentLibraryId()).toBeNull();

		usePreferencesStore.getState().setAutoSwitchOnSync(true);
		emit("CoreStarted");
		emit({ LibraryCreated: { ...newLibrary, source: "Sync" } });
		expect(client.getCurrentLibraryId()).toBe("incoming");
		expect(JSON.parse(storage.get("wingdrive-sidebar") ?? "null")).toMatchObject({
			state: { currentLibraryId: "incoming" },
		});
		cleanup();
		emit({ LibraryCreated: { ...newLibrary, id: "another", source: "Sync" } });
		expect(client.getCurrentLibraryId()).toBe("incoming");
	});

	test("keeps starting when core configuration cannot be read", async () => {
		const validResponse = respond;
		respond = async (request) => {
			if (Array.isArray(request) || request.method !== "query:config.app.get") return validResponse(request);
			return JSON.stringify({
				jsonrpc: "2.0", id: request.id, error: { code: -32000, message: "Config unavailable" },
			});
		};
		const client = new WingDriveClient();
		const cleanup = await initializeMobileClient(client, "Moto G7");

		expect(client.getCurrentLibraryId()).toBe("photos");
		cleanup();
	});
});
