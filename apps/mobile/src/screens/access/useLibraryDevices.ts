import { useTranslation } from "react-i18next";
import type { LibraryDevice } from "@wingdrive/ts-client/generated/types";
import { useCoreQuery } from "../../client";

/**
 * Whether the networking of this phone runs. Without it the core calls every device "not paired",
 * and to repeat that would send people to pair again.
 */
export function useNetworkRuns(): boolean {
	const { data } = useCoreQuery("network.status", null);
	return data?.running !== false;
}

/** Kind of a registered device and when it joined, so that a person recognizes it. */
export function useDeviceFacts() {
	const { t, i18n } = useTranslation("common");
	return (device: LibraryDevice) => {
		const joined = new Date(device.joined_at ?? "");
		return [
			device.kind && t(device.kind),
			!Number.isNaN(joined.getTime()) &&
				t("Joined on {{date}}", { date: joined.toLocaleDateString(i18n.language, { dateStyle: "medium" }) }),
		]
			.filter(Boolean)
			.join(" · ");
	};
}
