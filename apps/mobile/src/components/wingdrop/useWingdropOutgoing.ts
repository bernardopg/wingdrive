import { useCoreQuery } from "../../client";
import { IDLE_POLL_MS, RECEIVING_POLL_MS } from "./wingdropLogic";

export const OUTGOING_QUERY_KEY = ["core", "network.wingdrop.outgoing"];

/** Drops this phone sends, and how the last ones ended. Kept fresh by `WingdropGate`. */
export function useWingdropOutgoing() {
	return useCoreQuery("network.wingdrop.outgoing", null, {
		refetchInterval: (query) =>
			query.state.data?.some((drop) => drop.state === "sending") ? RECEIVING_POLL_MS : IDLE_POLL_MS,
	});
}
