import { useState } from "react";
import { ActivityIndicator, FlatList, Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import { CheckSquare, Square } from "phosphor-react-native";
import type { LibraryDevice } from "@wingdrive/ts-client/generated/types";
import { useCoreAction } from "../../client";
import { AccessProblem } from "../../components/access/AccessProblem";
import { Hint, RolePicker } from "../../components/access/AccessParts";
import { canConfirm, describeProblem, libraryState, ROLES, type GivenRole } from "../../components/access/accessLogic";
import { refreshAccess, useKeepAccess, useLibraryAccess } from "../../components/access/useAccess";
import { libraryAccessHref } from "../../components/access/WaitingEntry";
import { PairingPanel } from "../../components/PairingPanel";
import { WideButton } from "../../components/QuestionSheet";
import { ScreenHeader } from "../../components/ScreenHeader";
import { useColors } from "../../theme/AppTheme";
import { displayName } from "../../utils/defaultNames";
import { useDeviceFacts, useNetworkRuns } from "./useLibraryDevices";

/**
 * Makes this phone the manager of a library that is on several devices, and confirms those that are
 * the person's. Any of them could have registered itself, so none is selected at the start, and only
 * devices that were on screen are sent.
 */
export function ManageLibraryScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const queryClient = useQueryClient();
	const { id } = useLocalSearchParams<{ id: string }>();
	const { data, error, refetch } = useLibraryAccess(id);
	const networkRuns = useNetworkRuns();
	const keep = useKeepAccess();
	const { mutateAsync } = useCoreAction("access.manage_library");
	const [picked, setPicked] = useState<Record<string, GivenRole>>({});
	const [saving, setSaving] = useState(false);
	const [problem, setProblem] = useState<string | null>(null);
	const [pairing, setPairing] = useState(false);

	const others = data?.devices.filter((device) => !device.this_device) ?? [];
	const confirmable = networkRuns ? others.filter(canConfirm) : [];
	// A device that was unpaired meanwhile is no longer sent.
	const chosen = confirmable.filter((device) => picked[device.device_id]);
	const state = data && libraryState(data);
	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/settings"));

	const pick = (deviceId: string, role: GivenRole | null) => {
		const { [deviceId]: _, ...rest } = picked;
		setPicked(role ? { ...rest, [deviceId]: role } : rest);
	};
	const manage = async () => {
		if (saving) return;
		setSaving(true);
		setProblem(null);
		try {
			const access = await mutateAsync({
				library_id: id,
				devices: chosen.map(({ device_id }) => ({ device_id, role: picked[device_id] })),
			});
			keep(access);
			// The page of the library, which led here, shows what the core made of it.
			if (router.canGoBack()) router.back();
			else router.replace(libraryAccessHref(id));
		} catch (reason) {
			setProblem(t(describeProblem(reason)));
		} finally {
			setSaving(false);
			void refreshAccess(queryClient);
		}
	};

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top }}>
			<ScreenHeader title={t("Manage it on this phone")} onBack={goBack} />
			<FlatList
				data={state === "unnamed" ? others : []}
				keyExtractor={(device, index) => device.device_id ?? `${index}:${device.name}`}
				contentContainerStyle={{ padding: 16 }}
				ListHeaderComponent={
					data && state === "unnamed" ? (
						<>
							<Text className="text-ink text-xl font-bold mb-2">{displayName(data.library_name, t)}</Text>
							<Text className="text-ink">{t("This phone then decides which devices may use this library.")}</Text>
							<Hint>{t("If this phone breaks or is lost, the access stays as it is and nobody can change it.")}</Hint>
							<Hint>{t("A computer that is often on is the better manager.")}</Hint>
							{!networkRuns && (
								<Hint>{t("Networking is off on this phone, so it cannot tell which devices are paired. Turn it on in Settings.")}</Hint>
							)}
							<Text accessibilityRole="header" className="text-ink text-lg font-semibold mt-4">
								{t("Which of these devices are yours?")}
							</Text>
							<Text className="text-ink-dull text-sm mt-1 mb-3">
								{t("A device could add itself before the update. Pick only those that you know. The others get nothing.")}
							</Text>
							{confirmable.length > 0 && (
								<View className="mb-3">
									<WideButton
										label={t("These are all mine")}
										disabled={saving}
										onPress={() =>
											setPicked(
												Object.fromEntries(
													confirmable.map(({ device_id }) => [device_id, picked[device_id] ?? ("editor" as const)]),
												),
											)
										}
									/>
								</View>
							)}
						</>
					) : undefined
				}
				ListEmptyComponent={
					error && !data ? (
						<AccessProblem error={error} onRetry={() => void refetch()} />
					) : data ? (
						<View className="gap-4">
							<Text className="text-ink">
								{data.managed_here
									? t("This phone manages this library")
									: state === "alone"
										? t("No other device has this library.")
										: t("{{name}} manages this library", { name: data.manager_name ?? "" })}
							</Text>
							<WideButton label={t("Who may use this library")} onPress={() => router.replace(libraryAccessHref(id))} />
						</View>
					) : (
						<ActivityIndicator size="large" color={colors.link} />
					)
				}
				renderItem={({ item }) => (
					<RegisteredDevice
						device={item}
						role={item.device_id ? picked[item.device_id] : undefined}
						networkRuns={networkRuns}
						disabled={saving}
						onPick={pick}
						onPair={() => setPairing(true)}
					/>
				)}
			/>
			{state === "unnamed" && (
				<View className="px-4 pt-3 gap-2 border-t border-app-line" style={{ paddingBottom: insets.bottom + 12 }}>
					{problem && (
						<Text accessibilityRole="alert" className="text-status-error">
							{problem}
						</Text>
					)}
					<Text className="text-ink-dull text-sm text-center">
						{t("Selected: {{count}} of {{total}}", { count: chosen.length, total: others.length })}
					</Text>
					<WideButton
						label={t("Let this phone manage the library")}
						variant="accent"
						busy={saving}
						disabled={!networkRuns}
						onPress={() => void manage()}
					/>
				</View>
			)}
			{pairing && <PairingPanel isOpen onClose={() => setPairing(false)} />}
		</View>
	);
}

/** One registered device, with a box to select it or the reason why it cannot be confirmed here. */
function RegisteredDevice({
	device,
	role,
	networkRuns,
	disabled,
	onPick,
	onPair,
}: {
	device: LibraryDevice;
	role: GivenRole | undefined;
	networkRuns: boolean;
	disabled: boolean;
	onPick: (deviceId: string, role: GivenRole | null) => void;
	onPair: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const facts = useDeviceFacts()(device);
	const text = (
		<View className="flex-1">
			<Text className="text-ink text-base font-medium">{device.name}</Text>
			{!!facts && <Text className="text-ink-dull text-sm">{facts}</Text>}
		</View>
	);
	if (!networkRuns || !canConfirm(device)) {
		return (
			<View className="py-3 border-t border-app-line gap-2">
				{text}
				{networkRuns && (
					<>
						<Text className="text-ink-dull text-sm">
							{t("Not paired with this phone, so it cannot be confirmed here. Pair it first.")}
						</Text>
						<WideButton label={t("Pair {{name}}", { name: device.name })} onPress={onPair} />
					</>
				)}
			</View>
		);
	}
	const Icon = role ? CheckSquare : Square;
	return (
		<View className="py-1 border-t border-app-line">
			<Pressable
				accessibilityRole="checkbox"
				accessibilityLabel={[device.name, facts].filter(Boolean).join(", ")}
				accessibilityState={{ checked: !!role, disabled }}
				disabled={disabled}
				onPress={() => onPick(device.device_id, role ? null : "editor")}
				className="flex-row items-center gap-3 min-h-[56px] py-2"
			>
				<Icon size={26} color={role ? colors.link : colors.symbol.DEFAULT} weight={role ? "fill" : "regular"} />
				{text}
			</Pressable>
			{role && (
				<View className="pb-3">
					<RolePicker
						of={device.name}
						value={role}
						options={ROLES}
						disabled={disabled}
						onChange={(next) => onPick(device.device_id, next)}
					/>
				</View>
			)}
		</View>
	);
}
