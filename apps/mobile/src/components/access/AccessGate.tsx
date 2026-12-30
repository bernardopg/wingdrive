import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { AppState, ScrollView, Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import type { AccessRequest, DeviceAccess, Event } from "@wingdrive/ts-client/generated/types";
import { useWingDriveClient } from "../../client";
import { useAccessStore } from "../../stores/access";
import { useQuestionTurn } from "../../stores/questions";
import { QuestionOverlay, QuestionsBehind, QuestionSheet, WideButton } from "../QuestionSheet";
import { Hint } from "./AccessParts";
import { DeviceChoice } from "./DeviceChoice";
import { RequestSheet, type YesNoRequest } from "./RequestSheet";
import { lostAccess, unanswered } from "./accessLogic";
import { refreshAccess, refreshLibraries, useAccessRequests, useDevicesAccess, useLibrariesAccess } from "./useAccess";

const EVENT_TYPES = [
	"AccessChanged",
	"AccessRequested",
	"PairedDevicesChanged",
	"LibraryCreated",
	"LibraryOpened",
	"LibraryClosed",
	"LibraryDeleted",
	"ResourceChanged",
	"ResourceChangedBatch",
	// The app missed events, and nobody knows which.
	"Refresh",
] as const;

type Prompt =
	| { id: string; kind: "device"; access: DeviceAccess }
	| { id: string; kind: "request"; request: YesNoRequest }
	| { id: string; kind: "lost"; devices: DeviceAccess[] };

const isYesNo = (request: AccessRequest): request is YesNoRequest => request.question.type !== "look";

/** Whether the stored part of `useAccessStore` was read. Before that, nobody knows what was said already. */
const useStored = () =>
	useSyncExternalStore(
		(onChange) => useAccessStore.persist.onFinishHydration(onChange),
		() => useAccessStore.persist.hasHydrated(),
	);

/**
 * Asks about access on every screen: what a new device may see, who manages a library, and once
 * after the update which devices lost their access. Mounted once, next to the navigator.
 *
 * The core's lists are the only source of what is open. Events say when to read them again, and so
 * does returning to the app, because events sent while it was suspended are lost.
 */
export function AccessGate() {
	const client = useWingDriveClient();
	const queryClient = useQueryClient();
	const { data: devices } = useDevicesAccess();
	const { data: requests } = useAccessRequests();
	const libraries = useLibrariesAccess();
	const stored = useStored();
	const { told, quiet, asked, later } = useAccessStore();
	/** Stays on screen after its answer, until the person read the result. */
	const [held, setHeld] = useState<Prompt | null>(null);

	useEffect(() => {
		const refresh = () => void refreshAccess(queryClient);
		const subscription = AppState.addEventListener("change", (state) => {
			if (state === "active") refresh();
		});
		let unsubscribe: (() => void) | undefined;
		let cancelled = false;
		const handle = (event: Event) => {
			const change =
				typeof event !== "object"
					? null
					: "ResourceChanged" in event
						? event.ResourceChanged
						: "ResourceChangedBatch" in event
							? event.ResourceChangedBatch
							: null;
			// A device registers in a library without an event of its own.
			if (!change) refresh();
			else if (change.resource_type === "device") void refreshLibraries(queryClient);
		};
		const subscribe = async () => {
			try {
				const unsub = await client.subscribeFiltered({ event_types: EVENT_TYPES }, handle);
				if (cancelled) unsub();
				else unsubscribe = unsub;
			} catch {
				// Returning to the app and each open screen still read the state.
			}
			// A question can arrive between the first read and the subscription.
			if (!cancelled) refresh();
		};
		void subscribe();
		return () => {
			cancelled = true;
			unsubscribe?.();
			subscription.remove();
		};
	}, [client, queryClient]);

	const open = useMemo(() => (devices ? unanswered(devices) : undefined), [devices]);
	const lost = useMemo(
		() => (stored && !told && devices && libraries.loaded ? lostAccess(devices, libraries.data) : undefined),
		[devices, libraries, stored, told],
	);
	useEffect(() => {
		if (!stored || !open) return;
		const { tell, keepQuiet } = useAccessStore.getState();
		// Nobody lost anything, as on a new phone. Devices in a library are confirmed there.
		if (lost?.length === 0) tell(open.map((device) => device.device_id));
		else if (told) keepQuiet(open.map((device) => device.device_id));
	}, [lost, open, stored, told]);

	const prompts: Prompt[] = [];
	for (const access of devices ?? []) {
		const { device_id: id, choice } = access;
		// A device that is paired again keeps what single libraries gave it, and is asked about again.
		const isNew = stored && told && !quiet.includes(id) && open?.includes(access);
		if ((choice == null && asked.includes(id)) || isNew) prompts.push({ id: `device:${id}`, kind: "device", access });
	}
	const before = lost?.filter((device) => !asked.includes(device.device_id)) ?? [];
	if (before.length > 0) prompts.push({ id: "lost", kind: "lost", devices: before });
	for (const request of requests ?? []) {
		if (isYesNo(request) && !later.includes(request.id)) {
			prompts.push({ id: `request:${request.id}`, kind: "request", request });
		}
	}
	if (held && !prompts.some(({ id }) => id === held.id)) prompts.unshift(held);

	const turn = useQuestionTurn("access", prompts.map(({ id }) => id));
	const prompt = prompts.find(({ id }) => id === turn);
	if (!prompt) return null;

	const { ask, close, putOff, tell } = useAccessStore.getState();
	/** Closes the sheet and sends nothing. After an answer this only waits for the next read of the core. */
	const leave = () => {
		if (prompt.kind === "device") close(prompt.access.device_id);
		else if (prompt.kind === "request") putOff(prompt.request.id);
		else tell(open?.map((device) => device.device_id) ?? []);
		setHeld(null);
	};

	return (
		<QuestionOverlay onBack={leave}>
			<QuestionSheet>
				{prompt.kind === "device" ? (
					<DeviceChoice key={prompt.id} access={prompt.access} asks onAnswer={() => setHeld(prompt)} onClose={leave} />
				) : prompt.kind === "request" ? (
					<RequestSheet
						key={prompt.id}
						request={prompt.request}
						onAnswer={() => setHeld(prompt)}
						onClose={leave}
					/>
				) : (
					<LostAccess
						devices={prompt.devices}
						onChoose={() => {
							tell(open?.map((device) => device.device_id) ?? []);
							ask(prompt.devices.map((device) => device.device_id));
						}}
						onClose={leave}
					/>
				)}
			</QuestionSheet>
		</QuestionOverlay>
	);
}

/** Said once: the update took access that nobody had chosen. */
function LostAccess({ devices, onChoose, onClose }: { devices: DeviceAccess[]; onChoose: () => void; onClose: () => void }) {
	const { t } = useTranslation("common");
	return (
		<>
			<ScrollView>
				<Text accessibilityRole="header" className="text-ink text-lg font-semibold mb-2">
					{t("Paired devices see only what you choose")}
				</Text>
				<Text className="text-ink mb-2">
					{t("Before this update, every paired device could see your libraries. Nobody chose that, so these devices see nothing now:")}
				</Text>
				{devices.map((device) => (
					<Text key={device.device_id} className="text-ink text-base font-medium py-1">
						{device.device_name}
					</Text>
				))}
				<Hint>{t("They are still paired and can offer you files with Wingdrop.")}</Hint>
				<Hint>{t("You can choose later too, in the details of each device.")}</Hint>
			</ScrollView>
			<View className="pt-3 gap-2">
				<WideButton label={t("Choose what they see")} variant="accent" onPress={onChoose} />
				<WideButton label={t("Leave it so")} onPress={onClose} />
				<QuestionsBehind />
			</View>
		</>
	);
}
