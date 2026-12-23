import { useEffect, useRef } from "react";
import { AppState } from "react-native";
import AsyncStorage from "@react-native-async-storage/async-storage";
import { useTranslation } from "react-i18next";
import { jobAlert, useJobs } from "@wingdrive/ts-client";
import { WingMobileCore } from "wing-mobile-core";
import { useCoreQuery } from "../client";
import { NOTIFICATIONS_ASKED_KEY } from "../hooks/notifications";
import { askForNotifications } from "../hooks/useNotificationPermission";
import { getJobDisplayName, getJobTarget } from "./jobLogic";

/**
 * Notifies about tasks that ended while WingDrive was not on screen, as the notification settings
 * say. Mounted once, next to the navigator. The sound is the notification's own: the app plays none.
 */
export function JobAlerts() {
	const { t } = useTranslation("common");
	const { data: config } = useCoreQuery("config.app.get", null);
	const settings = config?.notifications;
	const announced = useRef(new Set<string>());

	const announce = (jobId: string, failed: boolean, endedType?: string) => {
		if (announced.current.has(jobId)) return;
		const listed = jobsRef.current.find((job) => job.id === jobId);
		const jobType = endedType ?? listed?.name;
		if (!jobType) return;
		announced.current.add(jobId);

		const ended = { jobType, actionType: listed?.action_context?.action_type };
		const open = AppState.currentState === "active";
		const alert = jobAlert(settings, ended, open);
		if (alert.notify) {
			const job = listed ?? { name: jobType, action_context: null };
			const target = getJobTarget(job);
			const name = t(getJobDisplayName(job));
			void WingMobileCore.showNotification({
				id: jobId,
				title: t(failed ? "Task failed" : "Task finished"),
				body: target ? `${name} · ${target}` : name,
				sound: alert.sound,
			}).catch((error: unknown) => console.warn("Notification not shown:", error));
		} else if (open && jobAlert(settings, ended, false).notify) {
			void askOnce();
		}
	};

	const { jobs } = useJobs({
		onJobCompleted: (jobId, jobType) => announce(jobId, false, jobType),
		onJobFailed: (jobId) => announce(jobId, true),
	});
	const jobsRef = useRef(jobs);
	useEffect(() => {
		jobsRef.current = jobs;
	}, [jobs]);

	return null;
}

/**
 * Asks for the permission after the first task the person started, when what it is for is plain.
 * Asking at launch, before anything ran, gets refused, and the systems do not ask twice.
 */
async function askOnce() {
	try {
		if (await AsyncStorage.getItem(NOTIFICATIONS_ASKED_KEY)) return;
		await AsyncStorage.setItem(NOTIFICATIONS_ASKED_KEY, "1");
		if (!(await WingMobileCore.notificationsAllowed())) await askForNotifications();
	} catch (error) {
		console.warn("Could not ask for notifications:", error);
	}
}
