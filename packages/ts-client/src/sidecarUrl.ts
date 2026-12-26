import type { SidecarVariant } from "./generated/types";

/**
 * Identity of one sidecar. `kind` and `format` accept the values of the `Sidecar`
 * records as well as those of a `WingPath`, which spell MessagePack differently.
 */
export interface SidecarAddress {
	contentId: string;
	kind: string;
	variant: SidecarVariant;
	format: string;
}

// `@` is legal in a path segment and part of the usual variant names.
const segment = (value: string) =>
	encodeURIComponent(value).replace(/%40/g, "@");

/**
 * Builds the preview URL that wing-server and the desktop host serve a sidecar at.
 *
 * Every part is escaped, because a `#`, `?` or `%` in a variant would otherwise cut
 * or change the path. Returns null when part of the identity is missing: the URL
 * would name another route and the web server would answer it with the app's page.
 */
export function sidecarUrl(
	serverUrl: string | null,
	libraryId: string | null,
	{ contentId, kind, variant, format }: SidecarAddress,
	token?: string | null,
): string | null {
	if (!serverUrl || !libraryId || !contentId || !kind || !variant || !format) {
		return null;
	}
	const path = [libraryId, contentId, kind, `${variant}.${format}`]
		.map(segment)
		.join("/");
	const url = `${serverUrl}/sidecar/${path}`;
	return token ? `${url}?token=${encodeURIComponent(token)}` : url;
}
