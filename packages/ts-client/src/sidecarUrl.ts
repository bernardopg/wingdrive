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
	/**
	 * `updated_at` of the `Sidecar` record, which changes each time the file is made again.
	 *
	 * With it, a browser keeps the file for good and the address changes with the file.
	 * Without it, the server is asked each time whether the file is still the same.
	 */
	updatedAt?: string;
}

// `@` is legal in a path segment and part of the usual variant names.
const segment = (value: string) =>
	encodeURIComponent(value).replace(/%40/g, "@");

/**
 * Builds the preview URL that wing-server and the desktop host serve a sidecar at.
 *
 * Every part is escaped, because a `#`, `?` or `%` in a variant would otherwise cut
 * or change the path. Returns null when part of the identity is missing, because
 * both servers refuse such an address.
 */
export function sidecarUrl(
	serverUrl: string | null,
	libraryId: string | null,
	{ contentId, kind, variant, format, updatedAt }: SidecarAddress,
	token?: string | null,
): string | null {
	if (!serverUrl || !libraryId || !contentId || !kind || !variant || !format) {
		return null;
	}
	const path = [libraryId, contentId, kind, `${variant}.${format}`]
		.map(segment)
		.join("/");
	const query = new URLSearchParams();
	if (updatedAt) query.set("v", updatedAt.replace(/\W/g, ""));
	if (token) query.set("token", token);
	const parameters = query.toString();
	return `${serverUrl}/sidecar/${path}${parameters && `?${parameters}`}`;
}
