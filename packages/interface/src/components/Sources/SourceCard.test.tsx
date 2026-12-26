import type { SourceInfo } from "@wingdrive/ts-client";
import { afterEach, expect, test } from "bun:test";
import { MemoryRouter } from "react-router";
import { cleanup, fakeDaemon, mount } from "../../__tests__/harness";

const { SourceCard } = await import("./SourceCard");

afterEach(cleanup);

const DAY = 24 * 60 * 60 * 1000;

async function card(overrides: Partial<SourceInfo>) {
	const source: SourceInfo = {
		id: "s", name: "Vault", data_type: "note", adapter_id: "obsidian", item_count: 4,
		last_synced: new Date(Date.now() - DAY - 1000).toISOString(), status: "idle", stale: false,
		...overrides,
	};
	const view = await mount(<MemoryRouter><SourceCard source={source} /></MemoryRouter>, {
		daemon: fakeDaemon({ "query:adapters.list": [] }),
	});
	const text = view.text();
	cleanup();
	return text;
}

test("a source card says when it last synced and when that failed", async () => {
	expect(await card({})).toContain("4 itemsUpdated 1d ago");
	expect(await card({ status: "error", stale: true })).toContain("Last sync failed. Last good sync: 1d ago");
	expect(await card({ status: "error", stale: true, last_synced: null })).toContain("No successful sync recorded");
	expect(await card({ stale: true, last_synced: null })).toContain("Never synced");
	expect(await card({ status: "syncing" })).toContain("Syncing now");
	const minutes = new Date(Date.now() - 5 * 60_000).toISOString();
	expect(await card({ last_synced: minutes })).toContain("Updated 5m ago");
	expect(await card({ last_synced: "2020-05-06T12:00:00Z" })).toContain("2020");
});
