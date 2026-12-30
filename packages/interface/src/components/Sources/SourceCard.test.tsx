import type { SourceInfo } from "@wingdrive/ts-client";
import { afterEach, expect, test } from "bun:test";
import { MemoryRouter } from "react-router";
import { cleanup, fakeDaemon, mount } from "../../__tests__/harness";

const { SourceCard } = await import("./SourceCard");

afterEach(cleanup);

const DAY = 24 * 60 * 60 * 1000;

async function card(overrides: Partial<SourceInfo>, language = "en") {
	const source: SourceInfo = {
		id: "s", name: "Vault", data_type: "note", adapter_id: "obsidian", item_count: 4,
		last_synced: new Date(Date.now() - DAY - 1000).toISOString(), status: "idle", stale: false, progress: null,
		...overrides,
	};
	const view = await mount(<MemoryRouter><SourceCard source={source} /></MemoryRouter>, {
		daemon: fakeDaemon({ "query:adapters.list": [] }),
		language,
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

test("a first import says how far it is instead of 0 items", async () => {
	const first = { status: "syncing", last_synced: null } as const;
	expect(await card({ ...first, item_count: 0 })).toContain("Importing…Syncing now");
	const importing = { phase: "importing", done: 1, total: null } as const;
	expect(await card({ ...first, item_count: 1, progress: importing })).toContain("Importing: 1 item so far");
	expect(await card({ ...first, item_count: 12345, progress: importing })).toContain("Importing: 12,345 items so far");
	const checking = { phase: "screening", done: 3000, total: 20000 } as const;
	expect(await card({ ...first, item_count: 20000, progress: checking })).toContain("Checking items: 3,000 of 20,000");

	// Once an import has finished, the count is the length of the list, also while another runs.
	expect(await card({ status: "syncing", item_count: 7, progress: checking })).toContain("7 itemsSyncing now");
	expect(await card({ status: "error", last_synced: null, stale: true, item_count: 7 })).toContain("7 items");

	expect(await card({ ...first, item_count: 12345, progress: importing }, "pt")).toContain("Importando: 12.345 itens até agora");
	expect(await card({ ...first, item_count: 20000, progress: checking }, "pt")).toContain("Verificando itens: 3.000 de 20.000");
});
