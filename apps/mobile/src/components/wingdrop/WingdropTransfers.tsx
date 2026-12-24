import { Alert, Pressable, Text, View } from "react-native";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { useCoreAction, useCoreQuery } from "../../client";
import { useJobs } from "../../hooks/useJobs";
import { explorerPathHref } from "../../screens/explorer/explorerRoute";
import { useWingdropStore } from "../../stores/wingdrop";
import { formatBytes } from "../../utils/formatBytes";
import { ProgressBar } from "../primitive";
import { StatusIndicator } from "../StatusIndicator";
import { INCOMING_QUERY_KEY, useWingdropIncoming } from "./useWingdropIncoming";
import { useWingdropOutgoing } from "./useWingdropOutgoing";
import { TimeLeft } from "./WingdropOfferSheet";
import { transfers, type Transfer } from "./wingdropLogic";

function parentFolder(path: string): string {
	return path.slice(0, path.lastIndexOf("/")) || "/";
}

/** Drops being sent and received, and how the last ones ended. Shows nothing when there are none. */
export function WingdropTransfers({ deviceId }: { deviceId?: string }) {
	const { t } = useTranslation("common");
	const router = useRouter();
	const queryClient = useQueryClient();
	const { data: drops } = useWingdropIncoming();
	const { data: outgoing } = useWingdropOutgoing();
	const { jobs, cancel: cancelJob } = useJobs();
	const sent = useWingdropStore((state) => state.sent);
	const results = useWingdropStore((state) => state.results);
	const { data: status } = useCoreQuery("core.status", {});
	const slug = status?.device_info.slug;
	const { mutateAsync: cancelDrop } = useCoreAction("network.wingdrop.cancel");

	const rows = transfers({ drops, outgoing, jobs, sent, results, deviceId });
	if (rows.length === 0) return null;

	const cancel = async (transfer: Transfer) => {
		if (transfer.direction === "out") {
			await cancelJob(transfer.id);
			return;
		}
		try {
			await cancelDrop({ drop_id: transfer.id });
		} catch (error) {
			Alert.alert(t("Could not cancel the transfer"), error instanceof Error ? error.message : String(error));
		} finally {
			void queryClient.invalidateQueries({ queryKey: INCOMING_QUERY_KEY });
		}
	};

	return (
		<View className="mb-6">
			<Text accessibilityRole="header" className="text-lg font-semibold text-ink mb-3">
				{t("Transfers")}
			</Text>
			<View className="rounded-lg bg-app-card border border-app-divider px-4">
				{rows.map((transfer, index) => (
					<TransferRow
						key={transfer.id}
						transfer={transfer}
						first={index === 0}
						onCancel={() => void cancel(transfer)}
						onReview={() => useWingdropStore.getState().review(transfer.id)}
						onShow={
							slug && transfer.paths[0]
								? () =>
										router.push(
											explorerPathHref({
												Physical: { device_slug: slug, path: parentFolder(transfer.paths[0]) },
											}),
										)
								: undefined
						}
					/>
				))}
			</View>
		</View>
	);
}

function TransferRow({
	transfer,
	first,
	onCancel,
	onReview,
	onShow,
}: {
	transfer: Transfer;
	first: boolean;
	onCancel: () => void;
	onReview: () => void;
	onShow?: () => void;
}) {
	const { t } = useTranslation("common");
	const title = t(transfer.title.key, { ...transfer.title.values });
	// A paused transfer has both: why it stands still, and how far it is.
	const detail =
		[
			transfer.detail && t(transfer.detail.key, { ...transfer.detail.values }),
			transfer.bytes && `${formatBytes(transfer.bytes.done)} / ${formatBytes(transfer.bytes.total)}`,
		]
			.filter(Boolean)
			.join(", ") || null;
	return (
		<View className={`py-3 gap-2 ${first ? "" : "border-t border-app-line"}`}>
			<View className="flex-row items-center gap-3">
				<View className="flex-1">
					<Text className="text-ink font-medium">{title}</Text>
					{transfer.severity && detail ? (
						<StatusIndicator severity={transfer.severity} label={detail} />
					) : (
						detail && <Text className="text-ink-dull text-sm">{detail}</Text>
					)}
					{transfer.expiresAt && <TimeLeft until={transfer.expiresAt} />}
				</View>
				{transfer.active && <RowButton label={t("Cancel")} hint={title} onPress={onCancel} />}
				{transfer.pending && <RowButton label={t("Review")} hint={title} onPress={onReview} />}
				{onShow && <RowButton label={t("Show")} hint={title} onPress={onShow} />}
			</View>
			{transfer.fraction !== null && <ProgressBar fraction={transfer.fraction} label={title} />}
		</View>
	);
}

function RowButton({ label, hint, onPress }: { label: string; hint: string; onPress: () => void }) {
	return (
		<Pressable
			accessibilityRole="button"
			// Every row has the same buttons, so each one also says what it acts on.
			accessibilityLabel={`${label}: ${hint}`}
			onPress={onPress}
			className="min-h-[48px] min-w-[48px] items-center justify-center px-2"
		>
			<Text className="text-accent font-medium">{label}</Text>
		</Pressable>
	);
}
