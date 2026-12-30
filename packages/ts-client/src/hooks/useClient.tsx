import { createContext, useContext, useEffect, type ReactNode } from "react";
import { QueryClient, QueryClientProvider, useQueryClient } from "@tanstack/react-query";
import type { WingDriveClient } from "../client";
import { refetchAfterLostEvents } from "./useNormalizedQuery";

// Export context so platforms can provide their own wrappers
export const WingDriveClientContext = createContext<WingDriveClient | null>(null);

// Create a singleton query client
export const queryClient = new QueryClient({
	defaultOptions: {
		queries: {
			staleTime: 30000, // 30 seconds
			gcTime: 300000, // 5 minutes
			retry: 1,
			refetchOnWindowFocus: true,
			refetchOnReconnect: true,
		},
	},
});

export interface WingDriveProviderProps {
	client: WingDriveClient;
	children: ReactNode;
}

/**
 * Provider for WingDriveClient + TanStack Query
 * Wrap your app with this to make the client available via hooks
 */
export function WingDriveProvider({ client, children }: WingDriveProviderProps) {
	return (
		<QueryClientProvider client={queryClient}>
			<WingDriveClientContext.Provider value={client}>
				<LostEvents />
				{children}
			</WingDriveClientContext.Provider>
		</QueryClientProvider>
	);
}

/**
 * Reads every query again when the daemon says that events were lost. One subscription for the
 * whole app, without a resource type: the daemon gives `"Refresh"` to no subscription that has one.
 */
export function LostEvents() {
	const client = useWingDriveClient();
	const queryClient = useQueryClient();
	useEffect(() => {
		let stopped = false;
		let unsubscribe: (() => void) | undefined;
		client
			.subscribeFiltered({ event_types: ["Refresh"] }, () => refetchAfterLostEvents(queryClient))
			.then((stop) => {
				if (stopped) stop();
				else unsubscribe = stop;
			})
			.catch((error: unknown) => {
				console.error("Failed to subscribe to lost events", error);
			});
		return () => {
			stopped = true;
			unsubscribe?.();
		};
	}, [client, queryClient]);
	return null;
}

/**
 * Hook to access the WingDrive client
 * Must be used within a WingDriveProvider
 */
export function useWingDriveClient(): WingDriveClient {
	const client = useContext(WingDriveClientContext);

	if (!client) {
		throw new Error("useWingDriveClient must be used within WingDriveProvider");
	}

	return client;
}

// Also export for direct use
export { useClient };
function useClient() {
	return useWingDriveClient();
}
