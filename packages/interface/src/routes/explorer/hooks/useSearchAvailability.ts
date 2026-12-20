import type { LocationsListOutput, WingPath } from "@wingdrive/ts-client";
import { useNormalizedQuery } from "../../../contexts/WingDriveContext";
import { findLocationRoot, searchAvailability } from "./searchQuery";

export function useSearchAvailability(path: WingPath | null, enabled: boolean) {
	const query = useNormalizedQuery<null, LocationsListOutput>({
		query: "locations.list",
		input: null,
		resourceType: "location",
		enabled,
	});
	const locations = query.data?.locations ?? [];
	const root = findLocationRoot(path, locations);
	const location = locations.find((item) => item.wing_path === root);
	return {
		root,
		ready: query.isSuccess,
		availability: !path ? "library" : query.isError ? "unknown" :
			query.isSuccess ? searchAvailability(location) : "checking",
	} as const;
}
