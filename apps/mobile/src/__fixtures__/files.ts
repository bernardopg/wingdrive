import type { File, WingPath } from "@wingdrive/ts-client";

export function physical(path: string, deviceSlug = "phone"): WingPath {
	return { Physical: { device_slug: deviceSlug, path } };
}

export function file(overrides: Partial<File> = {}): File {
	return {
		id: "report",
		wing_path: physical("/Documents/report.pdf"),
		kind: "File",
		name: "report",
		extension: "pdf",
		size: 2048,
		directory_size: null,
		content_identity: null,
		alternate_paths: [],
		tags: [],
		favorite: false,
		sidecars: [],
		image_media_data: null,
		video_media_data: null,
		audio_media_data: null,
		created_at: "2026-11-29T00:00:00Z",
		modified_at: "2026-11-29T00:00:00Z",
		accessed_at: null,
		content_kind: "document",
		is_local: true,
		duration_seconds: null,
		...overrides,
	};
}
