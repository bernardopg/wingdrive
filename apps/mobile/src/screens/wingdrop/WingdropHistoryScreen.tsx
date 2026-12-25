import { useState } from "react";
import { Alert, FlatList, Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { ArrowLeft } from "phosphor-react-native";
import type { WingdropHistoryEntry } from "@wingdrive/ts-client";
import { useCoreAction, useCoreQuery, useLibraryAction } from "../../client";
import { QueryError } from "../../components/QueryError";
import { StatusIndicator } from "../../components/StatusIndicator";
import { useWingdropHistory } from "../../components/wingdrop/useWingdropHistory";
import { filesMessage, historyEnd } from "../../components/wingdrop/wingdropLogic";
import { useWingdropStore } from "../../stores/wingdrop";
import { formatBytes } from "../../utils/formatBytes";
import { explorerPathHref } from "../explorer/explorerRoute";
import { useColors } from "../../theme/AppTheme";

const PAGE = 20;
const FILES = 50;
/** The core returns no more files than this at once. */
const MAX_FILES = 1000;

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

/** Every drop this phone sent or received and how it ended. */
export function WingdropHistoryScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const [limit, setLimit] = useState(PAGE);
	const { data, error, refetch } = useWingdropHistory(limit);
	const { data: status } = useCoreQuery("core.status", {});
	const slug = status?.device_info.slug;
	const { mutateAsync: clear } = useCoreAction("network.wingdrop.clear_history");

	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/network"));
	const remove = async (dropId: string | null) => {
		try {
			await clear({ drop_id: dropId });
			await refetch();
		} catch (error) {
			Alert.alert(t("Could not clear the history"), messageOf(error));
		}
	};
	const clearAll = () =>
		Alert.alert(
			t("Clear the Wingdrop history?"),
			t("Removes the list of drops that ended from this phone. The files stay where they are."),
			[
				{ text: t("Cancel"), style: "cancel" },
				{ text: t("Clear history"), style: "destructive", onPress: () => void remove(null) },
			],
		);
	const show = (path: string) => {
		if (!slug) return;
		const folder = path.slice(0, path.lastIndexOf("/")) || "/";
		router.push(explorerPathHref({ Physical: { device_slug: slug, path: folder } }));
	};

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top }}>
			<View className="flex-row items-center gap-2 px-2 border-b border-app-line">
				<Pressable
					accessibilityRole="button"
					accessibilityLabel={t("Go back")}
					onPress={goBack}
					className="min-h-[48px] min-w-[48px] items-center justify-center"
				>
					<ArrowLeft size={22} color={colors.ink.DEFAULT} weight="bold" />
				</Pressable>
				<Text accessibilityRole="header" numberOfLines={1} className="flex-1 text-ink text-xl font-semibold">
					{t("Wingdrop history")}
				</Text>
				{!!data?.entries.length && (
					<TextButton label={t("Clear")} accessibilityLabel={t("Clear history")} onPress={clearAll} />
				)}
			</View>
			<FlatList
				data={data?.entries ?? []}
				keyExtractor={(entry) => entry.drop_id}
				contentContainerStyle={{ padding: 16, paddingBottom: insets.bottom + 100 }}
				ListHeaderComponent={
					<Text className="text-ink-dull text-sm mb-3">
						{t("Drops that ended. This list stays on this phone.")}
					</Text>
				}
				ListEmptyComponent={
					error ? (
						<QueryError error={error} onRetry={() => void refetch()} />
					) : (
						<Text className="text-ink-dull py-6 text-center">
							{t(data ? "Nothing sent or received yet" : "Loading")}
						</Text>
					)
				}
				renderItem={({ item }) => (
					<HistoryRow entry={item} onRemove={() => void remove(item.drop_id)} onShow={slug ? show : undefined} />
				)}
				onEndReachedThreshold={0.5}
				onEndReached={() => {
					if (data?.next && data.entries.length >= limit) setLimit(limit + PAGE);
				}}
			/>
		</View>
	);
}

function HistoryRow({
	entry,
	onRemove,
	onShow,
}: {
	entry: WingdropHistoryEntry;
	onRemove: () => void;
	onShow?: (path: string) => void;
}) {
	const { t, i18n } = useTranslation("common");
	const [open, setOpen] = useState(false);
	const [sending, setSending] = useState(false);
	const { mutateAsync: retry } = useLibraryAction("network.wingdrop.retry");
	const { device_name: name, items, file_count: fileCount, arrived_files: arrived } = entry;
	const [first] = items;
	const more = entry.item_count - 1;
	const title = first ? (more > 0 ? t("{{name}} and {{count}} more", { name: first.name, count: more }) : first.name) : "";
	const files = filesMessage(fileCount);
	const { detail, severity } = historyEnd(entry);
	const end = [
		t(detail.key, { ...detail.values }),
		entry.result === "failed" && t("{{arrived}} of {{count}} files arrived", { arrived, count: fileCount }),
	]
		.filter(Boolean)
		.join(", ");
	const there = items.find((item) => item.exists && item.path)?.path;

	const sendAgain = async () => {
		setSending(true);
		try {
			const { job, gone_files: gone } = await retry({ drop_id: entry.drop_id });
			useWingdropStore.getState().trackSend(job.id, {
				deviceId: entry.device_id,
				deviceName: name,
				fileCount: fileCount - arrived - gone,
				startedAt: Date.now(),
			});
			if (gone > 0) {
				Alert.alert(
					t(
						gone === 1
							? "1 file is not on this phone any more, so it is not sent"
							: "{{count}} files are not on this phone any more, so they are not sent",
						{ count: gone },
					),
				);
			}
		} catch (error) {
			Alert.alert(t("Could not send again"), messageOf(error));
		} finally {
			setSending(false);
		}
	};

	return (
		<View className="rounded-lg bg-app-box border border-app-divider px-4 py-3 mb-3 gap-1">
			<Text numberOfLines={1} className="text-ink font-medium">
				{title}
			</Text>
			<Text className="text-ink-dull text-sm">
				{t(entry.direction === "sent" ? "To {{name}}" : "From {{name}}", { name })}
				{" · "}
				{new Date(entry.ended_at).toLocaleString(i18n.language, { dateStyle: "medium", timeStyle: "short" })}
			</Text>
			<Text className="text-ink-dull text-sm">
				{t(files.key, { ...files.values })}, {formatBytes(entry.total_bytes)}
			</Text>
			{severity ? <StatusIndicator severity={severity} label={end} /> : <Text className="text-ink-dull text-sm">{end}</Text>}
			<View className="flex-row flex-wrap gap-x-4">
				<TextButton
					label={t(open ? "Hide files" : "Show files")}
					accessibilityLabel={`${t(open ? "Hide files" : "Show files")}: ${title}`}
					onPress={() => setOpen(!open)}
				/>
				{entry.can_retry && (
					<TextButton
						label={t(arrived > 0 ? "Send missing files" : "Send again")}
						accessibilityLabel={`${t(arrived > 0 ? "Send missing files" : "Send again")}: ${title}`}
						disabled={sending}
						onPress={() => void sendAgain()}
					/>
				)}
				{onShow && there && (
					<TextButton label={t("Show")} accessibilityLabel={`${t("Show")}: ${title}`} onPress={() => onShow(there)} />
				)}
			</View>
			{open && (
				<>
					<HistoryFiles dropId={entry.drop_id} />
					<TextButton label={t("Remove from history")} onPress={onRemove} />
				</>
			)}
		</View>
	);
}

/** Each file of a drop, those that did not arrive first. */
function HistoryFiles({ dropId }: { dropId: string }) {
	const { t } = useTranslation("common");
	const [limit, setLimit] = useState(FILES);
	const { data, error, refetch } = useCoreQuery(
		"network.wingdrop.history_files",
		{ drop_id: dropId, arrived: null, offset: null, limit },
		// Files move while the list is closed.
		{ staleTime: 0, placeholderData: (previous) => previous },
	);
	if (!data) {
		return error ? (
			<QueryError error={error} onRetry={() => void refetch()} />
		) : (
			<Text className="text-ink-dull text-sm">{t("Loading")}</Text>
		);
	}
	const hidden = data.total - data.files.length;
	const rest = hidden + data.unlisted;
	return (
		<View className="gap-2 pt-1">
			{data.files.map((file) => (
				<View key={file.name} className="flex-row items-center gap-3">
					<Text numberOfLines={1} ellipsizeMode="middle" className="flex-1 text-ink text-sm">
						{file.name}
					</Text>
					<Text className={`text-xs ${file.arrived ? "text-ink-dull" : "text-status-error"}`}>
						{t(!file.arrived ? "Did not arrive" : file.exists ? "Arrived" : "Moved or deleted")}
					</Text>
				</View>
			))}
			{rest > 0 && <Text className="text-ink-dull text-sm">{t("and {{count}} more", { count: rest })}</Text>}
			{hidden > 0 && limit < MAX_FILES && (
				<TextButton label={t("Show more")} onPress={() => setLimit(Math.min(MAX_FILES, limit * 4))} />
			)}
		</View>
	);
}

function TextButton({
	label,
	accessibilityLabel = label,
	disabled = false,
	onPress,
}: {
	label: string;
	accessibilityLabel?: string;
	disabled?: boolean;
	onPress: () => void;
}) {
	return (
		<Pressable
			accessibilityRole="button"
			accessibilityLabel={accessibilityLabel}
			disabled={disabled}
			onPress={onPress}
			className={`min-h-[48px] min-w-[48px] self-start justify-center ${disabled ? "opacity-50" : ""}`}
		>
			<Text className="text-link font-medium">{label}</Text>
		</Pressable>
	);
}
