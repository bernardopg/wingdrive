import { useCoreQuery } from "../../client";
import { incomingPollInterval } from "./wingdropLogic";

export const INCOMING_QUERY_KEY = ["core", "network.wingdrop.incoming"];
export const PEERS_QUERY_KEY = ["core", "network.wingdrop.peers"];

/** Drops this phone receives. Every caller shares one cached read, kept fresh by `WingdropGate`. */
export function useWingdropIncoming() {
	return useCoreQuery("network.wingdrop.incoming", null, {
		refetchInterval: (query) => incomingPollInterval(query.state.data),
	});
}
