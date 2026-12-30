import { useNormalizedQuery } from "../../client";

/**
 * What the library calls this phone, for an address of a file on it.
 *
 * `core.status` has the slug from outside a library. Another member can have the same one here, and
 * the address would then lead to its files.
 *
 * Undefined while no library is open. The explorer shows no folder then either, so a finished drop
 * has no button to its folder.
 */
export function useOwnSlug(): string | undefined {
	const { data: devices } = useNormalizedQuery({
		query: "devices.list",
		input: { include_offline: true, include_details: false, show_paired: true },
		resourceType: "device",
	});
	return devices?.find((device) => device.is_current)?.slug;
}
