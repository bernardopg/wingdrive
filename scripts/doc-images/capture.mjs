#!/usr/bin/env bun
// Takes the documentation screenshots from the sample server and puts the WingDrive frame around them.
//
//   scripts/doc-images/demo-server.sh &
//   bun scripts/doc-images/capture.mjs            all of them
//   bun scripts/doc-images/capture.mjs overview   only the ones named
//
// Every capture uses WingDrive Dark, the default theme, and the sample files of demo-home.mjs. It needs
// playwright-core: install it anywhere and give its folder in PLAYWRIGHT_CORE.
import { mkdtempSync, readdirSync, rmSync, existsSync } from "node:fs";
import { createRequire } from "node:module";
import { cpus, homedir, tmpdir } from "node:os";
import { join } from "node:path";
import { add, save } from "./brand.mjs";

const root = join(import.meta.dirname, "../..");
const base = `http://127.0.0.1:${process.env.WINGDRIVE_DEMO_PORT ?? 18089}`;
const { chromium } = createRequire(import.meta.url)(process.env.PLAYWRIGHT_CORE ?? "playwright-core");
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function rpc(kind, method, payload, library = null) {
	const response = await fetch(`${base}/rpc`, {
		method: "POST",
		headers: { "content-type": "application/json" },
		body: JSON.stringify({ [kind]: { method, library_id: library, payload } }),
	});
	const answer = await response.json();
	if (answer.Error) throw new Error(`${method}: ${JSON.stringify(answer.Error)}`);
	return answer.JsonOk;
}

/** The library with the sample folders, their thumbnails and three tags. A second run changes nothing. */
async function prepare() {
	await rpc("Action", "action:config.app.update.input", { theme: "dark", language: "en" });
	const [library] = await rpc("Query", "query:libraries.list", { include_stats: false });
	const known = JSON.stringify(await rpc("Query", "query:locations.list", null, library.id));
	const missing = ["Pictures", "Documents", "Projects", "Music", "Videos"].filter((name) => !known.includes(`/home/sam/${name}`));
	for (const name of missing) {
		await rpc("Action", "action:locations.add.input", { path: { Physical: { device_slug: "studio", path: `/home/sam/${name}` } }, name, mode: "Deep" }, library.id);
	}
	if (missing.length) {
		await pause(6000);
		await rpc("Action", "action:media.thumbnail.input", { paths: ["/home/sam/Pictures"], size: 512, quality: 85 }, library.id);
		await pause(8000);
	}
	const tags = JSON.stringify(await rpc("Query", "query:tags.search", { query: "", limit: 50 }, library.id));
	for (const [name, color] of [["Trips", "#8B5CF6"], ["To print", "#F59E0B"], ["Work", "#10B981"]]) {
		if (tags.includes(`"${name}"`)) continue;
		await rpc("Action", "action:tags.create.input", { canonical_name: name, color, aliases: [], apply_to: null }, library.id);
	}
	const sources = await rpc("Query", "query:sources.list", { data_type: null }, library.id);
	for (const [adapter, name, config] of [
		["obsidian", "Garden notes", { vault_path: "/home/sam/Documents/Garden notes" }],
		["coding-sessions", "Coding sessions", { claude_dir: "/home/sam/.claude/projects" }],
	]) {
		if (sources.some((source) => source.adapter_id === adapter)) continue;
		await rpc("Action", "action:adapters.store.refresh.input", {}).catch(() => {});
		await rpc("Action", "action:adapters.store.install.input", { id: adapter, accept_permissions: true });
		const { id } = await rpc("Action", "action:sources.create.input", { name, adapter_id: adapter, config }, library.id);
		await rpc("Action", "action:sources.sync.input", { source_id: id }, library.id);
		await pause(5000);
	}
	return library.id;
}

const sidebar = (page, name) => page.getByText(name, { exact: true }).first().click();
async function open(page, ...folders) {
	await sidebar(page, folders[0]);
	await pause(900);
	for (const folder of folders.slice(1)) {
		await page.getByText(folder, { exact: true }).last().dblclick();
		await pause(900);
	}
}
async function view(page, name) {
	await page.getByRole("button", { name: "Views" }).first().click();
	await pause(300);
	await page.getByRole("button", { name, exact: true }).last().click();
	await page.keyboard.press("Escape");
	await pause(1200);
}
const file = (page, name) => page.getByText(name, { exact: true }).last();
const settings = async (page, section) => {
	await page.goto(`${base}/settings/${section}`);
	await pause(1800);
};

const dialog = (page) => page.getByRole("dialog").last();
/** The panel of a dialog, without the window behind it. */
async function panel(page) {
	await dialog(page).waitFor();
	await pause(1500);
	const form = dialog(page).locator("form");
	const box = await dialog(page).boundingBox();
	return box.width > 1000 ? form.first() : dialog(page);
}
async function search(page, words) {
	await page.getByRole("button", { name: /^(Search|Pesquisar|Buscar)$/ }).first().click();
	await pause(600);
	await page.keyboard.type(words, { delay: 40 });
	await pause(1500);
	await page.getByRole("button", { name: /^(Library|Biblioteca)$/ }).last().click();
	await pause(2500);
}
async function source(page, name, item) {
	await page.goto(`${base}/sources`);
	await page.getByText(name, { exact: true }).last().click();
	await pause(1500);
	if (item) await page.getByText(item, { exact: true }).last().click();
}
const adapter = (id) => async (page) => {
	await page.goto(`${base}/sources/adapters?adapter=${id}`);
	return panel(page);
};

/** A GitHub source needs an account, so these pages get the answers of a sample one. */
const GITHUB = { id: "7d2f1c1e-0000-4000-8000-000000000001", name: "GitHub (sam)", adapter_id: "github", data_type: "github", item_count: 48, last_synced: "2026-12-01T09:00:00+00:00", status: "idle", stale: false };
const ISSUES = [
	["issue:24", "Show the garden album on the home page", "2026-11-29", "The home page lists the newest trip only. Add the garden album below it, with four photos and a link to the rest."],
	["pull:23", "Read captions from the photo files", "2026-11-28", "Gallery now shows the caption that is stored in each photo. A photo without one shows its file name.\n\nTested with the Azores album, 12 photos."],
	["issue:21", "Gallery opens slowly with 400 photos", "2026-11-26", "It decodes every photo before it shows the first one."],
	["pull:20", "Decode only the photos on the screen", "2026-11-26", "Opens in 200 ms with 400 photos. It took three seconds before."],
	["issue:18", "Print view cuts the last row", "2026-11-20", "Print the Mountains album on A4. The last row is cut in half."],
	["repo:aurora-site", "sam/aurora-site", "2026-11-18", "A small site for trip photos."],
].map(([external_id, title, date, preview], i) => ({ id: `sample-${i}`, external_id, title, subtitle: "sam/aurora-site", preview, date: `${date}T12:00:00+00:00` }));
const COMMENTS = [
	["ana", "2026-11-28T14:20:00+00:00", "Works with the photos of my phone too. Can the caption wrap to a second line?"],
	["sam", "2026-11-28T15:05:00+00:00", "Yes, it wraps now."],
].map(([title, date, preview], i) => ({ id: `comment-${i}`, external_id: `comment:${i}`, title, subtitle: null, preview, date }));
const RELATED = [{ key: "child:comment.issue_id", direction: "child", model: "comment", label: "Comments", count: COMMENTS.length, count_capped: false, parent_deleted: false, items: COMMENTS, next_cursor: null }];
async function sampleGitHub(route) {
	const { method, payload } = Object.values(route.request().postDataJSON() ?? {})[0] ?? {};
	const mine = payload?.source_id === GITHUB.id;
	const answer = (value) => route.fulfill({ json: { JsonOk: value } });
	if (method === "query:sources.get" && mine) return answer(GITHUB);
	if (method === "query:sources.list_items" && mine) return answer(payload.offset ? [] : ISSUES);
	if (method === "query:sources.get_item" && mine) return answer(ISSUES.find((item) => item.id === payload.item_id));
	if (method === "query:sources.related" && mine) return answer({ groups: payload.item_id === ISSUES[1].id ? RELATED : [] });
	if (method === "query:adapters.list") {
		const { adapters } = await rpc("Query", "query:adapters.store.list", {});
		const { id, name, icon_svg } = adapters.find((adapter) => adapter.id === GITHUB.adapter_id);
		const installed = (await (await route.fetch()).json()).JsonOk;
		return answer([...installed.filter((adapter) => adapter.id !== id), { ...installed[0], id, name, icon_svg }]);
	}
	if (method !== "query:sources.list" && method !== "query:sources.search") return route.fallback();
	const real = (await (await route.fetch()).json()).JsonOk;
	if (method === "query:sources.list") return answer([GITHUB, ...real]);
	const words = payload.query.toLowerCase();
	const hits = ISSUES.filter((item) => `${item.title} ${item.preview}`.toLowerCase().includes(words)).map((item) => ({
		...item,
		snippet: item.preview.replace(new RegExp(words, "gi"), "\u0002$&\u0003"),
		source_id: GITHUB.id,
		source_name: GITHUB.name,
		adapter_id: "github",
		data_type: "github",
		flagged: false,
	}));
	const github = { source: { ...GITHUB, last_synced: new Date().toISOString() }, match_count: hits.length, pending_count: 0, failed: false };
	return answer({ hits: [...hits, ...real.hits], sources: [github, ...real.sources] });
}
/** The processor is the one of the computer that takes the picture. */
async function hideProcessor(route) {
	const text = await (await route.fetch()).text();
	return route.fulfill({ contentType: "application/json", body: text.replaceAll(cpus()[0].model, "Desktop processor") });
}
/** The store as it looks before anything, or everything, is installed. */
const store = (installed) => async (route) => {
	if (Object.values(route.request().postDataJSON() ?? {})[0]?.method !== "query:adapters.store.list") return route.fallback();
	const answer = await (await route.fetch()).json();
	for (const card of answer.JsonOk.adapters) card.installed_version = installed.includes(card.id) ? card.version : null;
	return route.fulfill({ json: answer });
};

const DOCS = "website/public/img/docs";
const RELEASE = "website/public/img/releases";
/** name: output, how it is framed, and the steps. Steps that return an element capture only that. */
const SHOTS = {
	overview: { output: "docs/public/WingOverview.webp", steps: async () => {} },
	grid: {
		output: "docs/public/WingGridView.webp",
		steps: async (page) => {
			await open(page, "Pictures", "Azores");
			await view(page, "Grid");
			await file(page, "Crater lake.jpg").click();
		},
	},
	list: {
		output: "docs/public/WingListView.webp",
		steps: async (page) => {
			await open(page, "Projects", "aurora-site");
			await view(page, "List");
			for (const folder of ["src", "components", "public"]) {
				await page.locator("div", { has: page.getByText(folder, { exact: true }) }).last().locator("xpath=ancestor-or-self::*[.//button][1]//button").first().click();
				await pause(700);
			}
			await file(page, "Header.tsx").click();
		},
	},
	columns: {
		output: "docs/public/WingColumnView.webp",
		steps: async (page) => {
			await open(page, "Pictures");
			await view(page, "Column");
			await file(page, "Azores").click();
			await pause(900);
			await file(page, "Coast road.jpg").click();
		},
	},
	media: {
		output: "docs/public/WingMediaView.webp",
		steps: async (page) => {
			await open(page, "Pictures");
			await view(page, "Media");
		},
	},
	size: {
		output: "docs/public/WingSizeView.webp",
		steps: async (page) => {
			await open(page, "Pictures");
			await view(page, "Size");
		},
	},
	context: {
		output: "docs/public/WingContextMenu.webp",
		steps: async (page) => {
			await open(page, "Pictures", "Azores");
			await view(page, "Grid");
			await file(page, "Coast road.jpg").click({ button: "right" });
			await pause(500);
			await page.getByText("Compress", { exact: true }).last().hover();
		},
	},
	search: {
		output: "docs/public/WingSearch.webp",
		steps: async (page) => {
			await open(page, "Pictures");
			await view(page, "Grid");
			await search(page, "ridge");
			await page.getByRole("button", { name: /^Filters/ }).click();
		},
	},
	integrations: { output: ["docs/public/WingIntegrations.webp", `${DOCS}/settings-integrations.webp`], steps: (page) => settings(page, "integrations") },
	theme: {
		output: "docs/public/WingThemeEditor.webp",
		steps: async (page) => {
			await settings(page, "appearance");
			await page.getByRole("button", { name: "New theme" }).click();
		},
	},
	themes: { output: "docs/public/WingThemes.webp", steps: (page) => settings(page, "appearance") },
	indexer: { output: `${DOCS}/settings-indexer.webp`, steps: (page) => settings(page, "indexer") },
	storage: {
		output: `${DOCS}/add-storage.webp`,
		kind: "panel",
		steps: async (page) => {
			await page.getByRole("button", { name: "Add Storage" }).first().click();
			return panel(page);
		},
	},
	cloud: {
		output: `${DOCS}/add-storage-cloud.webp`,
		kind: "panel",
		steps: async (page) => {
			await page.getByRole("button", { name: "Add Storage" }).first().click();
			await page.getByText("Cloud Storage", { exact: true }).last().click();
			return panel(page);
		},
	},
	pair: {
		output: `${DOCS}/pair-device.webp`,
		kind: "panel",
		steps: async (page) => {
			await page.getByRole("button", { name: "Pair", exact: true }).first().click();
			await page.getByRole("button", { name: "Generate Pairing Code" }).click();
			await pause(4000);
			return panel(page);
		},
	},
	"adapter-store": { output: "docs/public/WingAdapterStoreOfficial.webp", answers: [store(["obsidian"])], steps: (page) => page.goto(`${base}/sources/adapters`) },
	"adapter-obsidian": { output: ["docs/public/WingAdapterStore.webp", "docs/public/WingAdapterObsidianInstall.webp"], kind: "panel", answers: [store([])], steps: adapter("obsidian") },
	"adapter-github": { output: "docs/public/WingAdapterStoreDetail.webp", kind: "panel", answers: [store([])], steps: adapter("github") },
	"adapter-github-installed": { output: "docs/public/WingAdapterGitHubInstall.webp", kind: "panel", answers: [store(["github"])], steps: adapter("github") },
	"source-obsidian": { output: "docs/public/WingAdapterSource.webp", steps: (page) => source(page, "Garden notes") },
	"source-obsidian-item": { output: "docs/public/WingAdapterObsidianItem.webp", steps: (page) => source(page, "Garden notes", "Tomatoes") },
	"source-github-item": { output: "docs/public/WingAdapterGitHubItem.webp", answers: [sampleGitHub], steps: (page) => source(page, GITHUB.name, ISSUES[1].title) },
	"source-sessions-item": { output: "docs/public/WingAdapterCodingSessionsItem.webp", steps: (page) => source(page, "Coding sessions", "Fix the last line") },
	"release-grid": {
		output: `${RELEASE}/317-grid.webp`,
		steps: async (page) => {
			await open(page, "Pictures", "Azores");
			await view(page, "Grid");
		},
	},
	"release-kinds": { output: `${RELEASE}/317-kinds.webp`, steps: (page) => page.goto(`${base}/file-kinds`) },
	"release-preview": {
		output: `${RELEASE}/317-preview.webp`,
		steps: async (page) => {
			await open(page, "Pictures", "Azores");
			await view(page, "Grid");
			await file(page, "Last light.jpg").click();
			await page.keyboard.press("Space");
		},
	},
	"release-search": {
		output: `${RELEASE}/317-search.webp`,
		steps: async (page) => {
			await open(page, "Pictures");
			await view(page, "Grid");
			await search(page, "aurora");
			await page.getByRole("button", { name: /^Filters/ }).click();
			await pause(500);
			await page.getByRole("button", { name: /^Images/ }).click();
		},
	},
};
// The website guide to adapters, in both languages.
for (const language of ["en", "pt"]) {
	const into = (name) => `website/public/img/adapters/${name}-${language}.webp`;
	Object.assign(SHOTS, {
		[`web-store-${language}`]: { language, output: into("store"), answers: [store([])], steps: (page) => page.goto(`${base}/sources/adapters`) },
		[`web-details-${language}`]: { language, output: into("details"), kind: "panel", answers: [store([])], steps: adapter("obsidian") },
		[`web-form-${language}`]: {
			language,
			output: into("form"),
			kind: "panel",
			steps: async (page) => {
				await adapter("obsidian")(page);
				await dialog(page).getByRole("button", { name: /^(Add Source|Adicionar fonte)$/i }).click();
				return panel(page);
			},
		},
		[`web-items-${language}`]: { language, output: into("items"), steps: (page) => source(page, "Garden notes") },
		[`web-search-${language}`]: {
			language,
			output: into("search"),
			answers: [sampleGitHub],
			steps: async (page) => {
				await open(page, "Documents");
				await search(page, "garden");
			},
		},
		[`web-item-open-${language}`]: { language, output: into("item-open"), answers: [sampleGitHub], steps: (page) => source(page, GITHUB.name, ISSUES[0].title) },
	});
}

function browserPath() {
	const folder = join(homedir(), ".cache/ms-playwright");
	const build = readdirSync(folder).filter((name) => /^chromium-\d+$/.test(name)).sort().pop();
	return ["chrome-linux64/chrome", "chrome-linux/chrome"].map((path) => join(folder, build ?? "", path)).find(existsSync);
}

const wanted = process.argv.slice(2);
const names = wanted.length ? wanted : Object.keys(SHOTS);
const unknown = names.filter((name) => !SHOTS[name]);
if (unknown.length) throw new Error(`unknown: ${unknown.join(", ")}. Known: ${Object.keys(SHOTS).join(", ")}`);

await prepare();
const captures = mkdtempSync(join(tmpdir(), "wingdrive-shots-"));
const browser = await chromium.launch({ executablePath: process.env.CHROMIUM ?? browserPath() });
async function take(name) {
	const { output, kind = "window", answers = [], steps } = SHOTS[name];
	const context = await browser.newContext({ viewport: { width: 1360, height: 850 }, deviceScaleFactor: 2, colorScheme: "dark", reducedMotion: "reduce" });
	const page = await context.newPage();
	page.setDefaultTimeout(8000);
	for (const answer of [hideProcessor, ...answers]) await page.route("**/rpc", answer);
	try {
		await page.goto(`${base}/`);
		await page.getByText(/^(Overview|Visão geral)$/).first().waitFor();
		await pause(1500);
		const part = await steps(page);
		await pause(1200);
		const capture = join(captures, `${name}.png`);
		// A panel can start between two pixels, and then a line of the window behind it shows at the edge
		const box = part?.boundingBox ? await part.boundingBox() : null;
		const clip = box ? { x: Math.ceil(box.x) + 2, y: Math.ceil(box.y) + 2, width: Math.floor(box.width) - 5, height: Math.floor(box.height) - 5 } : undefined;
		await page.screenshot({ path: capture, clip });
		for (const target of [output].flat()) await add(capture, join(root, target), kind);
	} catch (error) {
		await page.screenshot({ path: join(captures, "..", `wingdrive-shot-failed-${name}.png`) }).catch(() => {});
		console.error(`${name}: ${error.message.split("\n")[0]}`);
		process.exitCode = 1;
	} finally {
		await context.close();
	}
}
try {
	// The language is a preference of the server, so one language ends before the other starts.
	for (const language of ["en", "pt"]) {
		const queue = names.filter((name) => (SHOTS[name].language ?? "en") === language);
		if (!queue.length) continue;
		await rpc("Action", "action:config.app.update.input", { language });
		const worker = async () => {
			while (queue.length) await take(queue.shift());
		};
		await Promise.all([worker(), worker(), worker()]);
	}
} finally {
	await browser.close();
	await rpc("Action", "action:config.app.update.input", { language: "en" });
	rmSync(captures, { recursive: true });
	save();
}
// Bun keeps running while Playwright still holds the pipe of the closed browser
process.exit();
