import type {
	File,
	FileCopyInput,
	FileDeleteInput,
	Location,
	LocationAddInput,
	WingPath,
} from "@wingdrive/ts-client";
import type { ClipboardMode } from "../../../stores/fileClipboard";
import { isInLocation, localPath } from "../fileLogic";

export function fileDeleteInput(file: Pick<File, "kind" | "wing_path">, hasTrash: boolean): FileDeleteInput {
	return {
		targets: { paths: [file.wing_path] },
		permanent: !hasTrash,
		recursive: file.kind === "Directory",
	};
}

export function filePasteInput(
	source: { mode: ClipboardMode; paths: WingPath[] },
	destination: WingPath,
): FileCopyInput {
	return {
		sources: { paths: source.paths },
		destination,
		overwrite: false,
		verify_checksum: false,
		preserve_timestamps: true,
		move_files: source.mode === "move",
		copy_method: "Auto",
		on_conflict: "AutoModifyName",
	};
}

export function isIndexedPath(
	path: string,
	deviceSlug: string | undefined,
	locations: readonly Pick<Location, "wing_path" | "index_mode">[] | undefined,
): boolean {
	return locations?.some((location) => {
		const root = localPath(location.wing_path, deviceSlug);
		return location.index_mode !== "None" && root != null && isInLocation(path, [root]);
	}) ?? false;
}

export function canAddLocalLocation(
	folder: WingPath | null,
	deviceSlug: string | undefined,
	locations: readonly Pick<Location, "wing_path">[] | undefined,
): boolean {
	const path = folder ? localPath(folder, deviceSlug) : null;
	if (!path) return false;
	const roots = (locations ?? [])
		.map((location) => localPath(location.wing_path, deviceSlug))
		.filter((root): root is string => !!root);
	return !isInLocation(path, roots);
}

export function locationInput(folder: WingPath, name: string): LocationAddInput {
	return { path: folder, name, mode: "Deep", job_policies: null };
}
