import { Alert } from "react-native";
import { useTranslation } from "react-i18next";
import { useJobs as useJobsCore, type UseJobsReturn } from "@wingdrive/ts-client";

const controlErrors = {
	pause: "Could not pause job",
	resume: "Could not resume job",
	cancel: "Could not cancel job",
};

/** Reports refused job controls to the person who requested them. */
export function useJobs(): UseJobsReturn {
	const { t } = useTranslation("common");
	return useJobsCore({
		onJobControlError: (operation, error) => {
			Alert.alert(t("Error"), error instanceof Error ? error.message : t(controlErrors[operation]));
		},
	});
}

// Re-export types for convenience
export type {SpeedSample, ExtendedJobListItem, GenericProgress} from '@wingdrive/ts-client';
