import { useMemo } from "react";
import { useQueries, useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { AccessRequest, LibraryAccess } from "@wingdrive/ts-client/generated/types";
import { useCoreQuery, useWingDriveClient } from "../../client";
import { waitingFor, type Waiting } from "./accessLogic";

const DEVICES = "access.devices";
const LIBRARY = "access.library";
const REQUESTS = "access.requests";

const key = (method: string) => ["core", method];

/** Reads every answer about access again. `AccessGate` calls it for each event that changes one. */
export function refreshAccess(queryClient: QueryClient) {
	return Promise.all([DEVICES, LIBRARY, REQUESTS].map((method) => queryClient.invalidateQueries({ queryKey: key(method) })));
}

export const refreshLibraries = (queryClient: QueryClient) => queryClient.invalidateQueries({ queryKey: key(LIBRARY) });
export const refreshRequests = (queryClient: QueryClient) => queryClient.invalidateQueries({ queryKey: key(REQUESTS) });

/** Shows what an action gave back before the next read arrives. */
export function useKeepAccess() {
	const queryClient = useQueryClient();
	return (access: LibraryAccess) => queryClient.setQueryData([...key(LIBRARY), { library_id: access.library_id }], access);
}

/**
 * What each paired device may see. The input names its field: the core of the phone reads an empty
 * object as no input at all and refuses it.
 */
export const useDevicesAccess = () => useCoreQuery(DEVICES, { device_id: null });

/** The questions of other devices that wait for this person. */
export const useAccessRequests = () => useCoreQuery(REQUESTS, null);

/** Who may use one library. */
export const useLibraryAccess = (libraryId: string) => useCoreQuery(LIBRARY, { library_id: libraryId });

/** Who may use each open library of this phone. A library that cannot be read is left out. */
export function useLibrariesAccess() {
	const client = useWingDriveClient();
	const libraries = useCoreQuery("libraries.list", { include_stats: false });
	return useQueries({
		queries: (libraries.data ?? []).map(({ id }) => ({
			queryKey: [...key(LIBRARY), { library_id: id }],
			queryFn: () => client.coreQuery<LibraryAccess>(LIBRARY, { library_id: id }),
		})),
		combine: (results) => ({
			data: results.flatMap(({ data }) => (data ? [data] : [])),
			/** Every library was read, or could not be */
			loaded: !!libraries.data && results.every((result) => !result.isPending),
		}),
	});
}

const NO_REQUESTS: AccessRequest[] = [];

/** Everything that waits for an answer, here or on the device of a manager. */
export function useWaiting(): Waiting[] {
	const { data: requests = NO_REQUESTS } = useAccessRequests();
	const { data: libraries } = useLibrariesAccess();
	return useMemo(() => waitingFor(requests, libraries), [libraries, requests]);
}
