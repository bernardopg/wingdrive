/// <reference types="bun" />

import { mock } from "bun:test";
import type { DocumentPickerResult } from "expo-document-picker";

/** What a picked file holds, by path. */
export const fileTexts = new Map<string, string>();
/** Files that exist in the fake cache folder, by path. */
export const diskFiles = new Set<string>();
export const pickDocuments = mock<(options: unknown) => Promise<DocumentPickerResult>>();
export const moveError: { current: Error | null } = { current: null };

const join = (parts: (string | { uri: string })[]) =>
	parts.map((part) => (typeof part === "string" ? encodeURIComponent(part).replace(/%2F/g, "/") : part.uri)).join("/");

class Directory {
	uri: string;
	constructor(...parts: (string | { uri: string })[]) {
		this.uri = join(parts);
	}
	get exists() {
		return [...diskFiles].some((path) => path.startsWith(`${this.uri}/`));
	}
	create() {}
	delete() {
		if (!this.exists) throw new Error("Directory does not exist");
		for (const path of diskFiles) if (path.startsWith(`${this.uri}/`)) diskFiles.delete(path);
	}
}

class File {
	uri: string;
	constructor(...parts: (string | { uri: string })[]) {
		this.uri = parts.length === 1 && typeof parts[0] === "string" ? parts[0] : join(parts);
	}
	async text() {
		return fileTexts.get(this.uri) ?? "";
	}
	delete() {
		diskFiles.delete(this.uri);
	}
	async move(target: File) {
		if (moveError.current) throw moveError.current;
		diskFiles.delete(this.uri);
		diskFiles.add(target.uri);
		this.uri = target.uri;
	}
}

// Both modules load the native Expo runtime on import.
mock.module("expo-file-system", () => ({ Directory, File, Paths: { cache: { uri: "file:///cache" } } }));
mock.module("expo-document-picker", () => ({ getDocumentAsync: pickDocuments }));

/** Makes the next pick return these documents, as copies with random names. */
export function pickNext(...names: string[]) {
	const assets = names.map((name, index) => {
		const uri = `file:///cache/DocumentPicker/${index}-random`;
		diskFiles.add(uri);
		return { name, uri, lastModified: 0 };
	});
	pickDocuments.mockResolvedValueOnce({ canceled: false, assets });
}

export function resetFileSystem() {
	diskFiles.clear();
	fileTexts.clear();
	moveError.current = null;
	pickDocuments.mockReset().mockResolvedValue({ canceled: true, assets: null });
}
