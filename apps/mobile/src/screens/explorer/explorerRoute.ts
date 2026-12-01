import type { Device, WingPath } from "@wingdrive/ts-client";
import type { Href } from "expo-router";

interface ExplorerRouteParams {
	type?: string;
	path?: string;
	view?: string;
	id?: string;
}

export type ExplorerParams =
	| { type: "path"; path: string }
	| { type: "view"; view: string; id?: string };

export function explorerParams(params: ExplorerRouteParams): ExplorerParams | undefined {
	if (params.type === "path" && params.path) return { type: "path", path: params.path };
	if (params.type === "view" && params.view) {
		return { type: "view", view: params.view, id: params.id };
	}
	return undefined;
}

export function explorerPath(params: ExplorerParams | undefined): WingPath | null {
	if (params?.type !== "path") return null;
	try {
		return JSON.parse(params.path) as WingPath;
	} catch {
		return null;
	}
}

export function explorerTitle(
	params: ExplorerParams | undefined,
	explicitTitle: string | undefined,
	devices: readonly Pick<Device, "id" | "name" | "slug">[] | undefined,
): string {
	if (params?.type === "view") {
		if (params.view === "devices") return "Devices";
		if (params.view === "recents") return "Recents";
		if (params.view === "favorites") return "Favorites";
		if (params.view === "device" && params.id) {
			return devices?.find((device) => device.id === params.id)?.name || "Device";
		}
	}

	if (params?.type === "path") {
		if (explicitTitle) return explicitTitle;
		const path = explorerPath(params);
		if (path && typeof path === "object" && "Physical" in path && typeof path.Physical?.path === "string") {
			const physical = path.Physical;
			const segments = physical.path.split("/").filter(Boolean);
			return segments.at(-1) || devices?.find((device) => device.slug === physical.device_slug)?.name || "Root";
		}
	}

	return "Explorer";
}

export function explorerPathHref(path: WingPath, title?: string): Href {
	return {
		pathname: "/explorer",
		params: {
			type: "path",
			path: JSON.stringify(path),
			...(title === undefined ? {} : { title }),
		},
	};
}
