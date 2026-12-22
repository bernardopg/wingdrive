import { useState } from "react";

/**
 * State of a pull to refresh. It follows only the refresh the person asked for: tied to a query's
 * `isRefetching`, the spinner also showed on every timed read and moved the whole list.
 */
export function usePullRefresh(refetch: () => Promise<unknown>) {
	const [refreshing, setRefreshing] = useState(false);
	const onRefresh = async () => {
		setRefreshing(true);
		try {
			await refetch();
		} finally {
			setRefreshing(false);
		}
	};
	return { refreshing, onRefresh: () => void onRefresh() };
}
