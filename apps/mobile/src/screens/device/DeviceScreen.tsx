import { useEffect, useState } from "react";
import { ActivityIndicator, Alert, Image, Pressable, RefreshControl, ScrollView, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { ArrowLeft, FolderOpen, PaperPlaneTilt } from "phosphor-react-native";
import { getDeviceIcon, type ConnectionMethod, type Volume } from "@wingdrive/ts-client";
import { formatTimeAgo } from "../../components/jobLogic";
import { DeviceAccessCard } from "../../components/access/DeviceAccessCard";
import { PairingPanel } from "../../components/PairingPanel";
import { Button, Card, SettingsGroup } from "../../components/primitive";
import { QueryError } from "../../components/QueryError";
import { StatusIndicator } from "../../components/StatusIndicator";
import { usePullRefresh } from "../../components/usePullRefresh";
import { TrustToggle } from "../../components/wingdrop/TrustToggle";
import { useWingdropSend } from "../../components/wingdrop/useWingdropSend";
import { WingdropTransfers } from "../../components/wingdrop/WingdropTransfers";
import { useWingdropStore } from "../../stores/wingdrop";
import { formatBytes } from "../../utils/formatBytes";
import { imageSource } from "../../utils/imageSource";
import { DeviceAlerts, phoneAlertAction, type AlertAction } from "../network/DeviceAlerts";
import { mustPairAgain, phoneStatus, type DeviceAlert } from "../network/peerStatus";
import { useNetworkPeers, type PeerWithStatus } from "../network/useNetworkPeers";
import { usePeerActions } from "../network/usePeerActions";
import { useThisPhone } from "../network/useThisPhone";
import { useColors } from "../../theme/AppTheme";

const CONNECTIONS = {
	LocalNetwork: "Local network",
	DirectInternet: "Direct over the internet",
	RelayProxy: "Through a relay",
	Tailscale: "Tailscale",
} satisfies Record<ConnectionMethod, string>;

/** Profile of one device: its state, what needs attention, and everything that can be done with it. */
export function DeviceScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const { id } = useLocalSearchParams<{ id: string }>();
	const network = useNetworkPeers();
	const phone = useThisPhone(network);
	const pull = usePullRefresh(() => Promise.all([network.refetch(), phone.refetch()]));
	const peer = network.peers.find((item) => item.id === id);

	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/network"));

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
					{peer?.name ?? t("Device")}
				</Text>
			</View>
			<ScrollView
				contentContainerStyle={{ padding: 16, paddingBottom: insets.bottom + 100 }}
				refreshControl={<RefreshControl {...pull} />}
			>
				{peer ? (
					<DeviceProfile
						peer={peer}
						phone={phone}
						volumes={network.volumes?.filter((volume) => volume.device_id === peer.id && volume.is_user_visible) ?? []}
						onUnpaired={goBack}
					/>
				) : network.error ? (
					<QueryError error={network.error} onRetry={() => void network.refetch()} />
				) : network.loaded ? (
					<Text className="text-ink-dull py-6 text-center">{t("This device is no longer paired")}</Text>
				) : (
					<ActivityIndicator size="large" color={colors.link} />
				)}
			</ScrollView>
		</View>
	);
}

function DeviceProfile({
	peer,
	phone,
	volumes,
	onUnpaired,
}: {
	peer: PeerWithStatus;
	phone: ReturnType<typeof useThisPhone>;
	volumes: Volume[];
	onUnpaired: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const { browse, unpair } = usePeerActions({ onUnpaired });
	const { pickAndSend } = useWingdropSend();
	const { device, paired } = peer;
	const [pairing, setPairing] = useState(false);
	const canSend = peer.isConnected && !mustPairAgain(peer);

	const alerts = peer.isCurrent ? phone.alerts : peer.alerts;
	// A phone whose networking stopped is not fine, whatever else is.
	const status = !peer.isCurrent
		? peer.status
		: phone.status && phone.status.severity !== "ok"
			? phone.status
			: phoneStatus(alerts);

	const actionFor = (alert: DeviceAlert): AlertAction | undefined => {
		const { jobId } = alert;
		if (jobId) {
			return { label: t("Dismiss"), onPress: () => useWingdropStore.getState().dismissFailure(jobId) };
		}
		if (alert.id === "not_paired_there" || alert.id === "identity_mismatch") {
			return { label: t("Pair again"), onPress: () => setPairing(true) };
		}
		if (!peer.isCurrent) return undefined;
		return phoneAlertAction(alert, t, {
			openStorageSettings: phone.openStorageSettings,
			restartBackgroundSync: () =>
				void phone
					.restartBackgroundSync()
					.catch((error: unknown) =>
						Alert.alert(t("Error"), error instanceof Error ? error.message : String(error)),
					),
		});
	};

	const hint = peer.isCurrent
		? null
		: !peer.isPaired
			? "Pair this device with your phone to send files to it."
			: !peer.isConnected
				? "Files can be sent when the device is connected."
				: null;

	return (
		<>
			<Card className="mb-6">
				<View className="flex-row items-center gap-4">
					{device && (
						<Image source={imageSource(getDeviceIcon(device))} className="w-14 h-14" style={{ resizeMode: "contain" }} />
					)}
					<View className="flex-1 gap-1">
						<Text className="text-ink text-lg font-semibold">{peer.name}</Text>
						<StatusIndicator severity={status.severity} label={t(status.key, { ...status.values })} size={18} />
						{!peer.isCurrent && !peer.isConnected && <LastSeen at={device?.last_seen_at ?? paired?.lastSeen} />}
					</View>
				</View>
			</Card>

			{alerts.length > 0 && (
				<Card className="mb-6 py-2">
					<Text accessibilityRole="header" className="text-ink font-semibold pt-2">
						{t("Needs attention")}
					</Text>
					<DeviceAlerts alerts={alerts} actionFor={actionFor} />
				</Card>
			)}

			<View className="flex-row gap-3 mb-2">
				{peer.isPaired && !peer.isCurrent && (
					<Button
						variant="accent"
						size="lg"
						disabled={!canSend}
						accessibilityRole="button"
						accessibilityLabel={t("Send files to {{name}}", { name: peer.name })}
						accessibilityState={{ disabled: !canSend }}
						className="flex-1"
						onPress={() => void pickAndSend(peer)}
					>
						<View className="flex-row items-center justify-center gap-2">
							<PaperPlaneTilt size={18} color={colors.accent.ink} weight="fill" />
							<Text className="text-accent-ink font-medium">{t("Send files")}</Text>
						</View>
					</Button>
				)}
				<Button
					variant="gray"
					size="lg"
					accessibilityRole="button"
					className="flex-1"
					onPress={() => browse(peer)}
				>
					<View className="flex-row items-center justify-center gap-2">
						<FolderOpen size={18} color={colors.ink.DEFAULT} weight="bold" />
						<Text className="text-ink font-medium">{t("Browse files")}</Text>
					</View>
				</Button>
			</View>
			<View className="mb-6">{hint && <Text className="text-ink-dull text-sm">{t(hint)}</Text>}</View>

			<WingdropTransfers deviceId={peer.isCurrent ? undefined : peer.id} />

			{peer.wingdrop && !peer.isCurrent && (
				<SettingsGroup header="Wingdrop" footer="Unpairing the device turns this off.">
					<TrustToggle peer={peer.wingdrop} config={phone.config?.wingdrop} />
				</SettingsGroup>
			)}

			{peer.isPaired && !peer.isCurrent && <DeviceAccessCard deviceId={peer.id} />}

			<DeviceInfo peer={peer} volumes={volumes} />

			{peer.isPaired && !peer.isCurrent && (
				<Button variant="gray" size="lg" accessibilityRole="button" onPress={() => unpair(peer)}>
					<Text className="text-status-error font-medium">{t("Unpair device")}</Text>
				</Button>
			)}

			{pairing && <PairingPanel isOpen onClose={() => setPairing(false)} />}
		</>
	);
}

function DeviceInfo({ peer, volumes }: { peer: PeerWithStatus; volumes: Volume[] }) {
	const { t } = useTranslation("common");
	const { device, paired } = peer;
	const type = device?.form_factor ?? paired?.deviceType;
	const connection = paired?.connectionMethod && t(CONNECTIONS[paired.connectionMethod]);
	const latency = paired?.latencyMs != null && t("{{latency}} ms", { latency: paired.latencyMs });
	const rows = [
		{ label: t("Type"), value: type && t(type) },
		{ label: t("System"), value: device?.os_version ?? paired?.osVersion ?? device?.os },
		{ label: t("Model"), value: device?.hardware_model },
		{ label: t("Processor"), value: device?.cpu_model },
		{ label: t("Memory"), value: device?.memory_total_bytes ? formatBytes(device.memory_total_bytes) : null },
		{ label: t("Connection"), value: [connection, latency].filter(Boolean).join(" · ") },
		// The version is read only while pairing, so it can be older than what runs now.
		{ label: t("WingDrive version when paired"), value: paired?.appVersion },
		...volumes.map((volume) => ({
			label: volume.display_name || volume.name,
			value: t("{{free}} free of {{total}}", {
				free: formatBytes(volume.available_space),
				total: formatBytes(volume.total_capacity),
			}),
		})),
		{ label: t("Device ID"), value: peer.id },
	].filter((row): row is { label: string; value: string } => !!row.value);
	return (
		<Card className="mb-6 py-1">
			<Text accessibilityRole="header" className="text-ink font-semibold py-2">
				{t("Information")}
			</Text>
			{rows.map((row, index) => (
				<View key={`${index}:${row.label}`} accessible className="py-2 border-t border-app-line">
					<Text className="text-ink-dull text-sm">{row.label}</Text>
					<Text selectable className="text-ink">{row.value}</Text>
				</View>
			))}
		</Card>
	);
}

/** "Last seen" keeps counting while the screen is open. */
function LastSeen({ at }: { at: string | undefined }) {
	const { t } = useTranslation("common");
	const [now, setNow] = useState(() => new Date());
	useEffect(() => {
		const timer = setInterval(() => setNow(new Date()), 60_000);
		return () => clearInterval(timer);
	}, []);
	const date = new Date(at ?? "");
	if (Number.isNaN(date.getTime())) return null;
	return <Text className="text-ink-dull text-sm">{t("Last seen: {{time}}", { time: formatTimeAgo(date, t, now) })}</Text>;
}
