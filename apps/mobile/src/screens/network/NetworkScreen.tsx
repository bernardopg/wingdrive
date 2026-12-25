import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React, { useState } from "react";
import { Alert, Pressable, RefreshControl, ScrollView, Text as NativeText, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { ArrowsClockwise, CaretRight, DotsThreeVertical, FolderOpen, Info, LinkBreak, PaperPlaneTilt } from "phosphor-react-native";
import { ActionsSheet, type SheetAction } from "../../components/ActionsSheet";
import { Card, Button } from "../../components/primitive";
import { PairingPanel } from "../../components/PairingPanel";
import { QueryError } from "../../components/QueryError";
import { StatusIndicator } from "../../components/StatusIndicator";
import { usePullRefresh } from "../../components/usePullRefresh";
import { useWingdropSend } from "../../components/wingdrop/useWingdropSend";
import { WingdropTransfers } from "../../components/wingdrop/WingdropTransfers";
import { DeviceAlerts, phoneAlertAction } from "./DeviceAlerts";
import { useNetworkPeers, type PeerWithStatus } from "./useNetworkPeers";
import { usePeerActions } from "./usePeerActions";
import { mustPairAgain } from "./peerStatus";
import { useThisPhone } from "./useThisPhone";
import { useColors } from "../../theme/AppTheme";


function PeerRow({
	peer,
	first,
	onOpen,
	onSend,
	onMore,
}: {
	peer: PeerWithStatus;
	first: boolean;
	onOpen: () => void;
	onSend: () => void;
	onMore: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const status = t(peer.status.key, { ...peer.status.values });
	const system = [peer.paired?.deviceType && t(peer.paired.deviceType), peer.paired?.osVersion]
		.filter(Boolean)
		.join(" · ");
	return (
		<View className={`flex-row items-center ${first ? "" : "border-t border-app-line"}`}>
			<Pressable
				accessibilityRole="button"
				accessibilityLabel={`${peer.name}, ${status}`}
				accessibilityHint={t("Opens the device details")}
				onPress={onOpen}
				onLongPress={onMore}
				className="flex-1 min-h-[56px] justify-center py-3 active:opacity-70"
			>
				<NativeText className="text-ink font-medium">{peer.name}</NativeText>
				<StatusIndicator severity={peer.status.severity} label={status} />
				{!!system && <NativeText className="text-ink-dull text-sm">{system}</NativeText>}
			</Pressable>
			{peer.isConnected && !mustPairAgain(peer) && (
				<Pressable
					accessibilityRole="button"
					accessibilityLabel={t("Send files to {{name}}", { name: peer.name })}
					onPress={onSend}
					className="min-h-[48px] min-w-[48px] items-center justify-center"
				>
					<PaperPlaneTilt size={22} color={colors.link} weight="fill" />
				</Pressable>
			)}
			<Pressable
				accessibilityRole="button"
				accessibilityLabel={t("More actions for {{name}}", { name: peer.name })}
				onPress={onMore}
				className="min-h-[48px] min-w-[48px] items-center justify-center"
			>
				<DotsThreeVertical size={22} color={colors.symbol.DEFAULT} weight="bold" />
			</Pressable>
		</View>
	);
}

export function NetworkScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const insets = useSafeAreaInsets();
	const router = useRouter();
	const [pairingMode, setPairingMode] = useState<"generate" | "join" | null>(null);
	const [selectedId, setSelectedId] = useState<string | null>(null);

	const network = useNetworkPeers();
	const phone = useThisPhone(network);
	const { openProfile, browse, unpair } = usePeerActions();
	const { pickAndSend } = useWingdropSend();
	const pull = usePullRefresh(() => Promise.all([network.refetch(), phone.refetch()]));

	const paired = network.peers.filter((peer) => peer.isPaired && !peer.isCurrent);
	const connected = paired.filter((peer) => peer.isConnected).length;
	const selected = paired.find((peer) => peer.id === selectedId);

	const actionsFor = (peer: PeerWithStatus): SheetAction[] => [
		...(mustPairAgain(peer)
			? [
					{
						label: "Pair again",
						icon: <ArrowsClockwise size={22} color={colors.symbol.DEFAULT} weight="bold" />,
						onPress: () => setPairingMode("generate"),
					},
				]
			: []),
		...(peer.isConnected && !mustPairAgain(peer)
			? [
					{
						label: "Send files",
						icon: <PaperPlaneTilt size={22} color={colors.symbol.DEFAULT} weight="bold" />,
						onPress: () => void pickAndSend(peer, { fromSheet: true }),
					},
				]
			: []),
		{
			label: "Browse files",
			icon: <FolderOpen size={22} color={colors.symbol.DEFAULT} weight="bold" />,
			onPress: () => browse(peer),
		},
		{
			label: "Device details",
			icon: <Info size={22} color={colors.symbol.DEFAULT} weight="bold" />,
			onPress: () => openProfile(peer),
		},
		{
			label: "Unpair",
			icon: <LinkBreak size={22} color={colors.status.error} weight="bold" />,
			onPress: () => unpair(peer),
			destructive: true,
		},
	];

	return (
		<View className="flex-1 bg-app">
			<ScrollView
				contentContainerStyle={{
					paddingTop: insets.top + 16,
					paddingBottom: insets.bottom + 100,
					paddingHorizontal: 16,
				}}
				refreshControl={<RefreshControl {...pull} />}
			>
				<Text accessibilityRole="header" className="text-2xl font-bold text-ink mb-6">
					Network
				</Text>

				<Card className="mb-6">
					<View className="flex-row items-center">
						<View className="flex-1">
							<Text className="text-ink font-medium">Network Status</Text>
							{phone.status ? (
								<StatusIndicator severity={phone.status.severity} label={t(phone.status.key)} />
							) : (
								<Text className="text-ink-dull text-sm">Loading</Text>
							)}
						</View>
						{network.loaded && (
							<NativeText
								accessibilityLabel={t("{{connected}} of {{total}} devices connected", {
									connected,
									total: paired.length,
								})}
								className="text-ink-dull text-sm"
							>
								{`${connected}/${paired.length}`}
							</NativeText>
						)}
					</View>
					{phone.network?.node_id && (
						<NativeText selectable className="text-ink-faint text-xs mt-3">
							{phone.network.node_id}
						</NativeText>
					)}
					<DeviceAlerts
						alerts={phone.alerts}
						actionFor={(alert) =>
							phoneAlertAction(alert, t, {
								openStorageSettings: phone.openStorageSettings,
								restartBackgroundSync: () =>
									void phone
										.restartBackgroundSync()
										.catch((error: unknown) =>
											Alert.alert(t("Error"), error instanceof Error ? error.message : String(error)),
										),
							})
						}
					/>
				</Card>

				<WingdropTransfers />

				<Pressable
					accessibilityRole="button"
					onPress={() => router.push("/wingdrop-history")}
					className="min-h-[48px] flex-row items-center justify-between rounded-lg bg-app-box border border-app-divider px-4 mb-6 active:bg-app-hover"
				>
					<NativeText className="text-ink font-medium">{t("Wingdrop history")}</NativeText>
					<CaretRight size={18} color={colors.symbol.DEFAULT} weight="bold" />
				</Pressable>

				<Text accessibilityRole="header" className="text-lg font-semibold text-ink mb-3">
					Paired Devices
				</Text>
				<Card className="mb-4 py-1">
					{network.error && paired.length > 0 && (
						<View className="pt-3">
							<StatusIndicator severity="warning" label={t("Could not refresh. This is the last known state.")} />
						</View>
					)}
					{paired.length > 0 ? (
						paired.map((peer, index) => (
							<PeerRow
								key={peer.id}
								peer={peer}
								first={index === 0}
								onOpen={() => openProfile(peer)}
								onSend={() => void pickAndSend(peer)}
								onMore={() => setSelectedId(peer.id)}
							/>
						))
					) : network.error ? (
						<QueryError error={network.error} onRetry={() => void network.refetch()} />
					) : (
						<Text className="text-ink-dull py-3">{network.loaded ? "No paired devices yet" : "Loading"}</Text>
					)}
					<DeviceAlerts
						alerts={network.callers.map((caller) => ({
							id: caller.nodeId,
							severity: "error" as const,
							key: "A device called {{name}} is paired with this phone, which has no record of it",
							values: { name: caller.name },
						}))}
						actionFor={() => ({ label: t("Pair again"), onPress: () => setPairingMode("generate") })}
					/>
				</Card>

				<View className="flex-row gap-3">
					<View className="flex-1">
						<Button variant="accent" onPress={() => setPairingMode("generate")}>
							<Text className="text-accent-ink font-medium">Generate Code</Text>
						</Button>
					</View>
					<View className="flex-1">
						<Button variant="gray" onPress={() => setPairingMode("join")}>
							<Text className="text-ink font-medium">Join with Code</Text>
						</Button>
					</View>
				</View>
			</ScrollView>

			{selected && (
				<ActionsSheet title={selected.name} actions={actionsFor(selected)} onClose={() => setSelectedId(null)} />
			)}

			<PairingPanel
				key={pairingMode ?? "closed"}
				isOpen={pairingMode !== null}
				initialMode={pairingMode ?? "generate"}
				onClose={() => {
					setPairingMode(null);
					void network.refetch();
				}}
			/>
		</View>
	);
}
