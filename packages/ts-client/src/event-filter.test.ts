import { describe, expect, it } from "bun:test";
import { Glob } from "bun";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { DEFAULT_EVENT_SUBSCRIPTION, eventName, isWantedEvent, NOISY_EVENTS } from "./event-filter";
import type { Event } from "./generated/types";

describe("event-filter", () => {
	it("exposes the default subscription list used by the desktop shell", () => {
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("CoreStarted");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("ResourceChanged");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("ResourceChangedBatch");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("ResourceDeleted");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("JobProgress");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("WingdropUpdated");
		expect(DEFAULT_EVENT_SUBSCRIPTION).toContain("WingdropTrustChanged");
	});

	it("does not include noisy events in the default subscription", () => {
		for (const event of NOISY_EVENTS) {
			expect(DEFAULT_EVENT_SUBSCRIPTION).not.toContain(event);
		}
	});

	it("marks indexing progress as noisy", () => {
		expect(NOISY_EVENTS).toEqual(["IndexingProgress"]);
	});

	it("contains no duplicates", () => {
		const unique = new Set(DEFAULT_EVENT_SUBSCRIPTION);
		expect(unique.size).toBe(DEFAULT_EVENT_SUBSCRIPTION.length);
	});
});

describe("events of a subscription", () => {
	const deleted = (resource_type: string): Event => ({ ResourceDeleted: { resource_type, resource_id: "a" } });

	it("have a name with and without data", () => {
		expect(eventName("Refresh")).toBe("Refresh");
		expect(eventName("CoreShutdown")).toBe("CoreShutdown");
		expect(eventName(deleted("file"))).toBe("ResourceDeleted");
	});

	it("are the ones that it names, and nothing else", () => {
		const jobs = { event_types: ["JobCompleted"] };
		expect(isWantedEvent({ JobCompleted: { job_id: "1" } } as Event, jobs)).toBe(true);
		for (const event of ["Refresh", "CoreStarted", deleted("file")] as Event[]) {
			expect(isWantedEvent(event, jobs)).toBe(false);
		}
		expect(isWantedEvent("CoreStarted", { event_types: [] })).toBe(true);
	});

	it("are about its kind of record, and lost events reach it too", () => {
		const files = { resource_type: "file" };
		expect(isWantedEvent(deleted("file"), files)).toBe(true);
		expect(isWantedEvent(deleted("tag"), files)).toBe(false);
		expect(isWantedEvent("Refresh", files)).toBe(true);
		expect(isWantedEvent("CoreStarted", files)).toBe(false);
	});

	it("keep their type in every handler: `any` hides that some events are strings", async () => {
		const root = join(import.meta.dir, "../../..");
		const untyped: string[] = [];
		for (const source of ["packages/ts-client/src", "packages/interface/src", "apps/tauri/src", "apps/web/src", "apps/mobile/src"]) {
			for await (const file of new Glob("**/*.{ts,tsx}").scan(join(root, source))) {
				const path = `${source}/${file.replaceAll("\\", "/")}`;
				// The transports carry events as they come, and the drag handlers have events of the browser.
				if (/\.test\.|\/(?:__tests__|generated)\/|\/transport\.ts$|\/DndProvider\.tsx$/.test(path)) continue;
				const text = readFileSync(join(root, path), "utf8");
				if (/subscribe|useEvent|useAllEvents/.test(text) && /\b(?:event|evt|ev|e): any\b/.test(text)) untyped.push(path);
			}
		}
		// The desktop bridge hands over the event of Tauri, which wraps the one of the core.
		expect(untyped).toEqual(["packages/ts-client/src/client.ts"]);
	});
});
