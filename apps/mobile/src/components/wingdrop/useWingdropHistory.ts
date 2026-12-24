import { useCoreQuery } from "../../client";

export const HISTORY_QUERY_KEY = ["core", "network.wingdrop.history"];

/** Drops of this phone that ended, newest first, also before a restart. Kept fresh by `WingdropGate`. */
export function useWingdropHistory(limit: number) {
	return useCoreQuery(
		"network.wingdrop.history",
		{ device_id: null, before: null, limit },
		{ placeholderData: (previous) => previous },
	);
}
