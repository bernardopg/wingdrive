import * as DocumentPicker from "expo-document-picker";
import { Directory, File, Paths } from "expo-file-system";

const OUTGOING = "wingdrop-outgoing";

export interface PickedFiles {
	/** Folder that holds the copies; pass it to `discardStage` when the send ends */
	stage: string;
	/** Absolute paths, each with the file's own name */
	paths: string[];
}

function pathOf(uri: string): string {
	return decodeURIComponent(uri.replace(/^file:\/\//, ""));
}

/** A name the core can use as one path component, whatever the provider called the document. */
export function stagedName(name: string | null | undefined, index: number): string {
	// eslint-disable-next-line no-control-regex
	const clean = (name ?? "").replace(/[/\\\u0000-\u001f]/g, "_").trim();
	return clean && clean !== "." && clean !== ".." ? clean : `file-${index + 1}`;
}

/**
 * Lets the user pick documents and returns real files with their own names. The picker hands out
 * copies named after a random id, and the receiver would see that id. Returns null when the user
 * cancels.
 */
export async function pickFiles(): Promise<PickedFiles | null> {
	const picked = await DocumentPicker.getDocumentAsync({ multiple: true, copyToCacheDirectory: true });
	if (picked.canceled || picked.assets.length === 0) return null;

	const stage = `${Date.now()}-${Math.random().toString(36).slice(2, 8)}`;
	try {
		const paths: string[] = [];
		for (const [index, asset] of picked.assets.entries()) {
			// One folder per file: two documents can have the same name.
			const folder = new Directory(Paths.cache, OUTGOING, stage, String(index));
			folder.create({ intermediates: true, idempotent: true });
			const target = new File(folder, stagedName(asset.name, index));
			const path = pathOf(target.uri);
			await new File(asset.uri).move(target);
			paths.push(path);
		}
		return { stage, paths };
	} catch (error) {
		discardStage(stage);
		throw error;
	}
}

/** Removes the copies made for one send. */
export function discardStage(stage: string) {
	try {
		new Directory(Paths.cache, OUTGOING, stage).delete();
	} catch {
		// Already gone; the system also clears the cache folder.
	}
}

/** Removes copies left by sends of an earlier session. */
export function discardAllStages() {
	try {
		const root = new Directory(Paths.cache, OUTGOING);
		if (root.exists) root.delete();
	} catch {
		// Tried again on the next start.
	}
}
