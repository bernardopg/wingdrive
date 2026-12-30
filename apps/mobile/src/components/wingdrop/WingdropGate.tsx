import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { Alert, AppState, Modal, Platform } from "react-native";
import { FullWindowOverlay } from "react-native-screens";
import { useRouter } from "expo-router";
import { useQueryClient } from "@tanstack/react-query";
import { useTranslation } from "react-i18next";
import { categoryAlert, type WingdropIncoming } from "@wingdrive/ts-client";
import type { EventOf, EventVariant } from "@wingdrive/ts-client";
import { WingMobileCore } from "wing-mobile-core";
import { useCoreAction, useCoreQuery, useWingDriveClient } from "../../client";
import { useJobs } from "../../hooks/useJobs";
import { useWingdropStore } from "../../stores/wingdrop";
import { discardAllStages, discardStage } from "./pickedFiles";
import { INCOMING_QUERY_KEY, PEERS_QUERY_KEY, useWingdropIncoming } from "./useWingdropIncoming";
import { HISTORY_QUERY_KEY } from "./useWingdropHistory";
import { OUTGOING_QUERY_KEY } from "./useWingdropOutgoing";
import {
	incomingAlerts,
	incomingNotices,
	offerToPrompt,
	outgoingResult,
	SEND_JOB,
	sendNotice,
	sendResult,
} from "./wingdropLogic";
import { WingdropNotice } from "./WingdropNotice";
import { WingdropOfferSheet } from "./WingdropOfferSheet";

/** Above every screen. On iOS a second `Modal` cannot open over one that is already presented. */
function Overlay({ onBack, children }: { onBack: () => void; children: ReactNode }) {
	if (Platform.OS === "ios") return <FullWindowOverlay>{children}</FullWindowOverlay>;
	return (
		<Modal transparent animationType="fade" onRequestClose={onBack}>
			{children}
		</Modal>
	);
}

/** The paired devices with their state, for every screen that shows them. */
const PAIRED_QUERY_KEY = ["core", "network.devices.list"];

const EVENT_TYPES = [
	"WingdropOffered",
	"WingdropUpdated",
	"WingdropSendUpdated",
	"WingdropHistoryCleared",
	"WingdropTrustChanged",
	"PairedDevicesChanged",
	"JobCompleted",
	"JobFailed",
	"JobCancelled",
] as const satisfies readonly EventVariant[];

/**
 * Receives Wingdrop on every screen: asks about offers, says how drops ended and removes the copies
 * made for sends. Mounted once, next to the navigator.
 *
 * Also reads the paired devices again when the core says that the state of one changed.
 *
 * The core's list of received drops is the only source of what is pending. Events just say when to
 * read it again, and so does returning to the app, because events sent while it was suspended are lost.
 */
export function WingdropGate() {
	const { t } = useTranslation("common");
	const router = useRouter();
	const client = useWingDriveClient();
	const queryClient = useQueryClient();
	const { data: drops } = useWingdropIncoming();
	const { data: config } = useCoreQuery("config.app.get", null);
	const { mutateAsync: respond } = useCoreAction("network.wingdrop.respond");
	const { mutate: updateConfig } = useCoreAction("config.app.update");
	const { jobs, isLoading: jobsLoading, error: jobsError } = useJobs();
	const snoozed = useWingdropStore((state) => state.snoozed);
	const sent = useWingdropStore((state) => state.sent);
	const results = useWingdropStore((state) => state.results);
	const notice = useWingdropStore((state) => state.notices[0]);

	const refreshHistory = useCallback(
		() => queryClient.invalidateQueries({ queryKey: HISTORY_QUERY_KEY }),
		[queryClient],
	);
	const refreshOffers = useCallback(
		() => queryClient.invalidateQueries({ queryKey: INCOMING_QUERY_KEY }),
		[queryClient],
	);
	const refresh = useCallback(
		() =>
			Promise.all([
				refreshOffers(),
				refreshHistory(),
				queryClient.invalidateQueries({ queryKey: OUTGOING_QUERY_KEY }),
				queryClient.invalidateQueries({ queryKey: PAIRED_QUERY_KEY }),
			]),
		[queryClient, refreshHistory, refreshOffers],
	);

	useEffect(() => () => useWingdropStore.getState().reset(), []);

	useEffect(() => {
		const subscription = AppState.addEventListener("change", (state) => {
			if (state === "active") void refresh();
		});
		return () => subscription.remove();
	}, [refresh]);

	useEffect(() => {
		let unsubscribe: (() => void) | undefined;
		let cancelled = false;
		const handle = (event: EventOf<(typeof EVENT_TYPES)[number]>) => {
			const { endSend } = useWingdropStore.getState();
			if ("WingdropOffered" in event || "WingdropUpdated" in event) {
				void refreshOffers();
				void refreshHistory();
			} else if ("WingdropHistoryCleared" in event) {
				// Clearing also empties the lists of drops that ended last.
				void refresh();
			} else if ("WingdropSendUpdated" in event) {
				// Comes before the end of the job, and says why.
				const { drop } = event.WingdropSendUpdated;
				const result = outgoingResult(drop);
				if (result) endSend(drop.job_id, result);
				void queryClient.invalidateQueries({ queryKey: OUTGOING_QUERY_KEY });
				void refreshHistory();
			} else if ("WingdropTrustChanged" in event) {
				void queryClient.invalidateQueries({ queryKey: PEERS_QUERY_KEY });
			} else if ("PairedDevicesChanged" in event) {
				void queryClient.invalidateQueries({ queryKey: PAIRED_QUERY_KEY });
				void queryClient.invalidateQueries({ queryKey: PEERS_QUERY_KEY });
			} else if ("JobCompleted" in event && event.JobCompleted.job_type === SEND_JOB) {
				endSend(event.JobCompleted.job_id, { status: "completed" });
			} else if ("JobFailed" in event && event.JobFailed.job_type === SEND_JOB) {
				endSend(event.JobFailed.job_id, { status: "failed", error: event.JobFailed.error });
			} else if ("JobCancelled" in event && event.JobCancelled.job_type === SEND_JOB) {
				endSend(event.JobCancelled.job_id, { status: "cancelled" });
			}
		};
		const subscribe = async () => {
			try {
				const unsub = await client.subscribeFiltered({ event_types: EVENT_TYPES }, handle);
				if (cancelled) unsub();
				else unsubscribe = unsub;
			} catch {
				// Polling and foreground refresh still cover a missing event stream.
			}
			// An offer can arrive between the first read and the subscription.
			if (!cancelled) void refresh();
		};
		void subscribe();
		return () => {
			cancelled = true;
			unsubscribe?.();
		};
	}, [client, queryClient, refresh, refreshHistory, refreshOffers]);

	// The core keeps this until it is closed, so it shows once per phone, not once per start.
	const reviewShown = useRef(false);
	const reviewSenders = config?.wingdrop?.review_senders === true;
	useEffect(() => {
		if (!reviewSenders || reviewShown.current) return;
		reviewShown.current = true;
		const seen = () => updateConfig({ wingdrop_review_senders: false });
		Alert.alert(
			t("Paired devices ask again before sending files"),
			t("WingDrive removed the option to accept files from every paired device. You can still accept them automatically, one device at a time, in each device's details."),
			[
				{ text: t("Keep asking"), style: "cancel", onPress: seen },
				{ text: t("Choose devices"), onPress: () => { seen(); router.navigate("/network"); } },
			],
			{ cancelable: false },
		);
	}, [reviewSenders, router, t, updateConfig]);

	const previousDrops = useRef<WingdropIncoming[] | undefined>(undefined);
	useEffect(() => {
		if (!drops) return;
		const completed = new Set(previousDrops.current?.filter((drop) => drop.state === "completed").map((drop) => drop.offer.id));
		if (drops.some((drop) => drop.state === "completed" && !completed.has(drop.offer.id))) {
			void queryClient.invalidateQueries({ queryKey: ["query:files.directory_listing"] });
		}
		useWingdropStore.getState().notify(incomingNotices(previousDrops.current, drops));
		// Offers wait only a few minutes, so the person hears of them outside the app too.
		const alert = categoryAlert(config?.notifications, "wingdrop", AppState.currentState === "active");
		if (alert.notify) {
			for (const message of incomingAlerts(previousDrops.current, drops)) {
				void WingMobileCore.showNotification({
					id: message.id,
					title: t(message.key, { ...message.values }),
					body: message.body,
					sound: alert.sound,
				}).catch((error: unknown) => console.warn("Notification not shown:", error));
			}
		}
		previousDrops.current = drops;
	}, [config?.notifications, drops, queryClient, t]);

	// Says how each send ended, once, and removes the copies it was made from. Those of a send that
	// failed stay until the next start, so that the history can send them again.
	const reported = useRef(new Set<string>());
	useEffect(() => {
		for (const [jobId, drop] of Object.entries(sent)) {
			if (reported.current.has(jobId)) continue;
			const result = sendResult(jobs.find((job) => job.id === jobId), results[jobId]);
			if (!result) continue;
			reported.current.add(jobId);
			const store = useWingdropStore.getState();
			if (!results[jobId]) store.endSend(jobId, result);
			if (drop.stage && result.status !== "failed") {
				discardStage(drop.stage);
				store.clearStage(jobId);
			}
			const ended = sendNotice(jobId, drop, result);
			if (ended) store.notify([ended]);
		}
	}, [jobs, results, sent]);

	// The background service can keep a send alive after the interface restarts.
	const swept = useRef(false);
	useEffect(() => {
		if (swept.current || jobsLoading || jobsError) return;
		swept.current = true;
		const sending = jobs.some(
			(job) => job.name === SEND_JOB && !["completed", "failed", "cancelled"].includes(job.status),
		);
		if (!sending && Object.keys(useWingdropStore.getState().sent).length === 0) discardAllStages();
	}, [jobs, jobsError, jobsLoading]);

	const prompt = offerToPrompt(drops, snoozed);
	const answer = async (dropId: string, accept: boolean) => {
		try {
			await respond({ drop_id: dropId, accept });
		} finally {
			// Awaited, so the sheet stays until the list no longer has the offer waiting.
			await refreshOffers();
		}
	};
	const dismissNotice = useCallback(() => {
		if (notice) useWingdropStore.getState().dismissNotice(notice.id);
	}, [notice]);

	return (
		<>
			{notice && (
				<WingdropNotice
					notice={notice}
					onDismiss={dismissNotice}
					onOpen={() => {
						dismissNotice();
						router.navigate("/network");
					}}
				/>
			)}
			{prompt && (
				<Overlay onBack={() => useWingdropStore.getState().snooze(prompt.offer.id)}>
					<WingdropOfferSheet
						key={prompt.offer.id}
						offer={prompt.offer}
						destination={config?.wingdrop.effective_destination}
						onAnswer={(accept) => answer(prompt.offer.id, accept)}
						onLater={() => useWingdropStore.getState().snooze(prompt.offer.id)}
					/>
				</Overlay>
			)}
		</>
	);
}
