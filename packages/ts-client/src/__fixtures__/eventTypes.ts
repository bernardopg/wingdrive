/**
 * Wrong uses of events that must not compile. The type checker reads this file, and nothing runs
 * it: each `@ts-expect-error` is an error of its own once the line below it is accepted.
 */
import type { WingDriveClient } from "../client";

export function wrongUses(client: WingDriveClient) {
	// @ts-expect-error "Refresh" is a string, and `in` throws on it.
	void client.subscribeFiltered({ event_types: ["JobCompleted", "Refresh"] }, (event) => "JobCompleted" in event);
	void client.subscribeFiltered({ event_types: ["JobCompleted", "Refresh"] }, (event) =>
		event === "Refresh" ? null : event.JobCompleted.job_id,
	);
	// @ts-expect-error The handler gets no event that the filter does not name.
	void client.subscribeFiltered({ event_types: ["JobCompleted"] }, (event) => event.JobFailed);
	// @ts-expect-error No event has this name.
	void client.subscribeFiltered({ event_types: ["JobDone"] }, () => {});
}
