import { createHash } from "node:crypto";
import type { Lang } from "./strings";

type AdapterText = { summary: string; description: string };

export type StoreAdapter = AdapterText & {
	id: string;
	name: string;
	version: string;
	author: string;
	license: string;
	categories: string[];
	trust: "official" | "verified" | "community";
	platforms: string[];
	permissions: { read?: string[]; network?: string[]; secrets?: string[]; tools?: string[] };
	source: { type: "local" | "git"; path?: string; repository?: string; commit: string };
	icon: { url: string; sha256: string; png?: { url: string; sha256: string; size: number } };
	iconData?: string;
	i18n?: { pt?: Partial<AdapterText> };
};

type Catalog = { sequence: number; adapters: StoreAdapter[] };

export const REGISTRY = "https://github.com/bernardopg/wingdrive-adapters";
const INDEX = `${REGISTRY}/releases/latest/download/index.json`;
const request = { headers: { "User-Agent": "wingdrive-site-build" } };

let cached: Promise<Catalog> | undefined;

export function catalog(): Promise<Catalog> {
	return (cached ??= loadCatalog());
}

async function loadCatalog(): Promise<Catalog> {
	try {
		const res = await fetch(INDEX, { ...request, signal: AbortSignal.timeout(15_000) });
		if (!res.ok) throw new Error(`HTTP ${res.status}`);
		const index = await res.json();
		if (!Number.isSafeInteger(index.sequence) || !Array.isArray(index.adapters)) {
			throw new Error("Invalid adapter index");
		}
		const adapters: StoreAdapter[] = index.adapters;
		const ids = new Set<string>();
		for (const adapter of adapters) {
			if (typeof adapter.id !== "string" || !/^[a-z0-9][a-z0-9_-]*$/.test(adapter.id) || ids.has(adapter.id)) {
				throw new Error("Invalid or duplicate adapter ID");
			}
			ids.add(adapter.id);
		}
		adapters.sort((a, b) => a.name.localeCompare(b.name));
		await Promise.all(adapters.map(async (adapter) => (adapter.iconData = await iconData(adapter))));
		return { sequence: index.sequence, adapters };
	} catch (err) {
		const message = `Adapter index lookup failed: ${err}`;
		if (process.env.CI) throw new Error(message);
		console.warn(message);
		return { sequence: 0, adapters: [] };
	}
}

type SignedIndex = { index: Uint8Array; signature: string; sequence: number };

let signed: Promise<SignedIndex | undefined> | undefined;

/**
 * The newest signed index and its signature, byte for byte, for `/adapters/index.json` and
 * `/adapters/index.json.minisig`. The index comes from the latest registry release; the signature
 * comes from the release of that same sequence (`index-<sequence>`), so the pair always matches
 * even when a publish lands between the two downloads. The app verifies the signature, so the
 * site is only a mirror.
 */
export function signedIndex(): Promise<SignedIndex | undefined> {
	return (signed ??= loadSignedIndex());
}

async function loadSignedIndex(): Promise<SignedIndex | undefined> {
	try {
		const res = await fetch(INDEX, { ...request, signal: AbortSignal.timeout(15_000) });
		if (!res.ok) throw new Error(`HTTP ${res.status}`);
		const index = new Uint8Array(await res.arrayBuffer());
		const sequence = JSON.parse(new TextDecoder().decode(index)).sequence;
		if (!Number.isSafeInteger(sequence)) throw new Error("Invalid adapter index");
		const url = `${REGISTRY}/releases/download/index-${sequence}/index.json.minisig`;
		const sig = await fetch(url, { ...request, signal: AbortSignal.timeout(15_000) });
		if (!sig.ok) throw new Error(`HTTP ${sig.status} for ${url}`);
		const signature = await sig.text();
		if (!signature.includes(`trusted comment: wingdrive-adapters index ${sequence}\n`)) {
			throw new Error(`The signature of index ${sequence} names another sequence`);
		}
		return { index, signature, sequence };
	} catch (err) {
		const message = `Signed adapter index lookup failed: ${err}`;
		if (process.env.CI) throw new Error(message);
		console.warn(message);
		return;
	}
}

export function webUrl(value?: string, base?: string): string | undefined {
	if (!value) return;
	try {
		const url = new URL(value, base);
		if ((url.protocol === "https:" || url.protocol === "http:") && !url.username && !url.password) {
			return url.href;
		}
	} catch {
		return;
	}
}

async function iconData(adapter: StoreAdapter): Promise<string | undefined> {
	try {
		const url = webUrl(adapter.icon.url);
		if (!url) return;
		const res = await fetch(url, { ...request, signal: AbortSignal.timeout(10_000) });
		if (!res.ok) return;
		const bytes = Buffer.from(await res.arrayBuffer());
		if (createHash("sha256").update(bytes).digest("hex") !== adapter.icon.sha256) return;
		return `data:image/svg+xml;base64,${bytes.toString("base64")}`;
	} catch {
		return;
	}
}

export function adapterText(adapter: StoreAdapter, lang: Lang): AdapterText {
	const translated = lang === "pt" ? adapter.i18n?.pt : undefined;
	return {
		summary: translated?.summary?.trim() || adapter.summary,
		description: translated?.description?.trim() || adapter.description,
	};
}

const platforms: Record<string, string> = { linux: "Linux", macos: "macOS", windows: "Windows", android: "Android", ios: "iOS" };

export function platformLabel(platform: string): string {
	return Object.hasOwn(platforms, platform) ? platforms[platform] : platform;
}
