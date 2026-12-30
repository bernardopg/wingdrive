import { useState } from "react";
import { ActivityIndicator, Alert, FlatList, Pressable, RefreshControl, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { CaretRight, Clock } from "phosphor-react-native";
import type { DeviceLibrary, LibraryAccess, LibraryDevice } from "@wingdrive/ts-client/generated/types";
import { useCoreAction } from "../../client";
import { AccessProblem } from "../../components/access/AccessProblem";
import { Hint, LibraryCode, RolePicker } from "../../components/access/AccessParts";
import {
	canConfirm,
	describeProblem,
	libraryState,
	lockedMessage,
	originMessage,
	roleText,
	ROLES,
	type GivenRole,
	type LibraryState,
} from "../../components/access/accessLogic";
import { refreshAccess, useAccessRequests, useDevicesAccess, useKeepAccess, useLibraryAccess } from "../../components/access/useAccess";
import { deviceAccessHref } from "../../components/access/WaitingEntry";
import { PairingPanel } from "../../components/PairingPanel";
import { Card, SettingsToggle } from "../../components/primitive";
import { WideButton } from "../../components/QuestionSheet";
import { ScreenHeader } from "../../components/ScreenHeader";
import { StatusIndicator } from "../../components/StatusIndicator";
import { usePullRefresh } from "../../components/usePullRefresh";
import { useAccessStore } from "../../stores/access";
import { useColors } from "../../theme/AppTheme";
import { displayName } from "../../utils/defaultNames";
import { useDeviceFacts, useNetworkRuns } from "./useLibraryDevices";

/** Who may use one library: its manager with the code, the switch for every paired device, and the devices. */
export function LibraryAccessScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const { id } = useLocalSearchParams<{ id: string }>();
	const { data, error, refetch } = useLibraryAccess(id);
	const { data: devices } = useDevicesAccess();
	const networkRuns = useNetworkRuns();
	const pull = usePullRefresh(async () => refetch());
	const [pairing, setPairing] = useState(false);
	const state = data && libraryState(data);

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top }}>
			<ScreenHeader
				title={t("Who may use this library")}
				onBack={() => (router.canGoBack() ? router.back() : router.replace("/settings"))}
			/>
			<FlatList
				data={data?.devices ?? []}
				keyExtractor={(device, index) => device.device_id ?? `${index}:${device.name}`}
				contentContainerStyle={{ padding: 16, paddingBottom: insets.bottom + 32 }}
				refreshControl={<RefreshControl {...pull} />}
				ListHeaderComponent={
					data && state ? (
						<>
							<Text className="text-ink text-xl font-bold mb-3">{displayName(data.library_name, t)}</Text>
							{error && (
								<View className="mb-3">
									<StatusIndicator severity="warning" label={t("Could not refresh. This is the last known state.")} />
								</View>
							)}
							{!networkRuns && (
								<Card className="mb-4 py-2">
									<Hint>{t("Networking is off on this phone, so it cannot tell which devices are paired. Turn it on in Settings.")}</Hint>
								</Card>
							)}
							<ManagerCard access={data} state={state} />
							<EveryPairedDevice access={data} state={state} />
							<Text accessibilityRole="header" className="text-ink text-lg font-semibold mb-2">
								{t("Devices")}
							</Text>
						</>
					) : undefined
				}
				ListEmptyComponent={
					data ? (
						<Text className="text-ink-dull py-3">{t("No other device has this library.")}</Text>
					) : error ? (
						<AccessProblem error={error} onRetry={() => void refetch()} />
					) : (
						<ActivityIndicator size="large" color={colors.link} />
					)
				}
				renderItem={({ item }) => (
					<DeviceRow
						device={item}
						here={devices
							?.find((device) => device.device_id === item.device_id)
							?.libraries.find((library) => library.library_id === id)}
						state={state ?? "alone"}
						managerName={data?.manager_name ?? ""}
						networkRuns={networkRuns}
						onOpen={(deviceId) => router.push(deviceAccessHref(deviceId))}
						onPair={() => setPairing(true)}
					/>
				)}
			/>
			{pairing && <PairingPanel isOpen onClose={() => setPairing(false)} />}
		</View>
	);
}

/** Who decides about the library, or what it waits for. Waiting is a question and no error. */
function ManagerCard({ access, state }: { access: LibraryAccess; state: LibraryState }) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const { data: requests } = useAccessRequests();
	const name = access.manager_name ?? "";
	const request = requests?.find(
		({ question }) => question.type === "manager" && question.library_id === access.library_id,
	);
	const waits = state === "unnamed" || state === "unconfirmed" || !!request;

	return (
		<Card className="mb-6 gap-1">
			{waits && (
				<View className="flex-row items-center gap-2 mb-1">
					<Clock size={20} color={colors.link} weight="fill" />
					<Text className="flex-1 text-link font-semibold">
						{state === "unconfirmed" && !request ? t("Waiting for {{name}}", { name }) : t("Waiting for your answer")}
					</Text>
				</View>
			)}
			{state === "alone" && (
				<>
					<Text className="text-ink">{t("Only this phone has this library.")}</Text>
					<Hint>{t("This phone becomes its manager when you first give a device access.")}</Hint>
					<Hint>{t("If this phone then breaks or is lost, the access stays as it is and nobody can change it.")}</Hint>
				</>
			)}
			{state === "unnamed" && (
				<>
					<Text className="text-ink">
						{t("Several devices have this library, and nobody manages it yet. They exchange no changes until you answer.")}
					</Text>
					<Hint>{t("Your files stay readable on this phone. Changes travel after the answer.")}</Hint>
					{!request && (
						<Hint>
							{t("A computer that is often on is the best manager. Name it there, in the settings of this library. This phone then asks you once.")}
						</Hint>
					)}
				</>
			)}
			{state === "here" && (
				<>
					<Text className="text-ink text-base font-medium">{t("This phone manages this library")}</Text>
					{access.code && <LibraryCode code={access.code} />}
					<Hint>{t("Each other device asks once whether this phone may manage the library. Accept it there when the digits are the same.")}</Hint>
					<Hint>{t("If this phone breaks or is lost, the access stays as it is and nobody can change it.")}</Hint>
				</>
			)}
			{(state === "there" || state === "unconfirmed") && (
				<>
					<Text className="text-ink text-base font-medium">
						{name ? t("{{name}} manages this library", { name }) : t("Another device manages this library")}
					</Text>
					{access.code && <LibraryCode code={access.code} />}
					<Hint>{t("The screen of the manager shows the same digits.")}</Hint>
					{state === "unconfirmed" && (
						<Hint>
							{t("{{name}} still has to confirm this phone. Changes travel after that, and your files stay readable here.", { name })}
						</Hint>
					)}
				</>
			)}
			{request ? (
				<WideButton
					label={t("Answer {{name}}", { name: request.device_name })}
					variant="accent"
					onPress={() => useAccessStore.getState().review([request.id])}
				/>
			) : (
				state === "unnamed" && (
					<WideButton
						label={t("Manage it on this phone")}
						onPress={() => router.push({ pathname: "/manage-library", params: { id: access.library_id } })}
					/>
				)
			)}
		</Card>
	);
}

/** The switch for every device that is paired. It shows what the core has, also after a failed change. */
function EveryPairedDevice({ access, state }: { access: LibraryAccess; state: LibraryState }) {
	const { t } = useTranslation("common");
	const queryClient = useQueryClient();
	const keep = useKeepAccess();
	const { mutateAsync } = useCoreAction("access.set_every_paired_device");
	const [saving, setSaving] = useState(false);
	const role = access.every_paired_device ?? null;
	const canChange = state === "here" || state === "alone";
	const locked = lockedMessage({ can_change: canChange, manager_name: access.manager_name });

	const change = async (next: GivenRole | null) => {
		if (saving) return;
		setSaving(true);
		try {
			keep(await mutateAsync({ library_id: access.library_id, role: next }));
		} catch (error) {
			Alert.alert(t("Could not change the access"), t(describeProblem(error)));
		} finally {
			setSaving(false);
			void refreshAccess(queryClient);
		}
	};

	return (
		<View className="mb-6">
			<SettingsToggle
				label="Every paired device"
				description="Also a device that you pair later. Not one that another device introduced, before you answer for it."
				value={role !== null}
				disabled={!canChange || saving}
				// The smaller role first. Nobody can add or delete anything before the person picks that.
				onValueChange={(on) => void change(on ? "viewer" : null)}
				isFirst
				isLast
			/>
			<View className="px-4 pt-2 gap-1">
				{role &&
					(canChange && role !== "manager" ? (
						<RolePicker
							of={t("Every paired device")}
							value={role}
							options={ROLES}
							disabled={saving}
							onChange={(next) => void change(next)}
						/>
					) : (
						<Text className="text-ink">{t(roleText(role))}</Text>
					))}
				{locked && <Text className="text-ink-dull text-sm">{t(locked.key, { ...locked.values })}</Text>}
				{role && canChange && <Hint>{t("A device keeps what it already copied, also after its access ends.")}</Hint>}
			</View>
		</View>
	);
}

function DeviceRow({
	device,
	here,
	state,
	managerName,
	networkRuns,
	onOpen,
	onPair,
}: {
	device: LibraryDevice;
	/** What the device may do on this phone. The library itself names only what was given to each one. */
	here: DeviceLibrary | undefined;
	state: LibraryState;
	managerName: string;
	networkRuns: boolean;
	onOpen: (deviceId: string) => void;
	onPair: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const facts = useDeviceFacts()(device);
	const { device_id: id, this_device: own } = device;
	const decided = state === "here" && here ? here : undefined;
	const role = decided ? decided.role : device.role;
	const origin = decided && decided.given !== decided.role ? originMessage(decided) : null;
	// Only the manager acts on a device, so only there its pairing matters.
	const decides = state === "here" || state === "unnamed";
	const unpaired = decides && networkRuns && !own && !!id && !device.paired;

	const status = role
		? t(roleText(role))
		: state === "unnamed" && !own
			? t("Waiting for your answer")
			: state === "unconfirmed" && own
				? t("Waiting for {{name}}", { name: managerName })
				: state === "here"
					? t("No access")
					: null;
	const body = (
		<View className="flex-1">
			<Text className="text-ink text-base font-medium">{own ? `${device.name} · ${t("This phone")}` : device.name}</Text>
			{!!facts && <Text className="text-ink-dull text-sm">{facts}</Text>}
			{status && <Text className="text-ink mt-0.5">{status}</Text>}
			{origin && <Text className="text-ink-dull text-sm">{t(origin.key, { ...origin.values })}</Text>}
			{!id && <Text className="text-ink-dull text-sm">{t("It has access and has not joined yet.")}</Text>}
			{unpaired && (
				<Text className="text-ink-dull text-sm">
					{t("Not paired with this phone, so it cannot be confirmed here. Pair it first.")}
				</Text>
			)}
		</View>
	);

	if (state === "here" && canConfirm(device)) {
		return (
			<Pressable
				accessibilityRole="button"
				accessibilityHint={t("Changes what this device may see")}
				onPress={() => onOpen(device.device_id)}
				className="flex-row items-center min-h-[56px] py-3 border-t border-app-line active:opacity-70"
			>
				{body}
				<CaretRight size={18} color={colors.symbol.DEFAULT} weight="bold" />
			</Pressable>
		);
	}
	return (
		<View className="py-3 border-t border-app-line gap-2">
			{body}
			{unpaired && <WideButton label={t("Pair {{name}}", { name: device.name })} onPress={onPair} />}
		</View>
	);
}
