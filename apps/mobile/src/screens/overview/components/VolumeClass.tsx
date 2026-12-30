import { useTranslation } from "react-i18next";
import { Alert, Pressable, View } from "react-native";
import type { DiskType, Volume } from "@wingdrive/ts-client";
import { useLibraryAction } from "../../../client";
import { LocalizedText as Text } from "../../../i18n/LocalizedText";
import { classSource, DISK_TYPE_CHOICES, DISK_TYPE_LABELS, signalPhrase, volumeClass } from "./diskType";

interface VolumeClassProps {
	volume: Volume;
	/** Whether the disk belongs to this phone. Its type is chosen there. */
	isLocal: boolean;
}

/** What WingDrive thinks a disk is, the signals behind it, and the choice of the user. */
export function VolumeClass({ volume, isLocal }: VolumeClassProps) {
	const { t } = useTranslation("common");
	const setClass = useLibraryAction("volumes.set_class");
	const detected = volume.disk_type ?? "Unknown";
	const signals = volume.class_evidence?.signals ?? [];
	const chosen = volume.user_class ?? null;

	const choose = async (value: DiskType | null) => {
		if (value === chosen) return;
		try {
			await setClass.mutateAsync({ volume_id: volume.id, class: value });
		} catch (error) {
			Alert.alert(t("Could not save the disk type"), String(error));
		}
	};

	return (
		<View className="px-4 py-3 gap-3">
			<View className="flex-row flex-wrap items-baseline gap-x-2">
				<Text className="text-ink text-base">{t(DISK_TYPE_LABELS[volumeClass(volume)])}</Text>
				<Text className="text-ink-dull text-sm">{t(classSource(volume))}</Text>
			</View>
			{chosen && (
				<Text className="text-ink-dull text-sm">
					{detected === "Unknown"
						? t("WingDrive cannot tell what this disk is.")
						: t("WingDrive detects: {{type}}", { type: t(DISK_TYPE_LABELS[detected]) })}
				</Text>
			)}
			<View className="gap-1">
				{signals.length > 0 ? (
					signals.map((signal) => {
						const { key, values } = signalPhrase(signal);
						return (
							<Text key={signal.type} className="text-ink-dull text-sm">
								{`• ${t(key, { ...values })}`}
							</Text>
						);
					})
				) : (
					<Text className="text-ink-dull text-sm">There is no information about this disk.</Text>
				)}
			</View>
			{!isLocal ? (
				<Text className="text-ink-dull text-sm">Choose the type on the device that has this disk.</Text>
			) : !volume.is_tracked ? (
				<Text className="text-ink-dull text-sm">Track this volume to choose its type.</Text>
			) : (
				<View className="flex-row flex-wrap gap-2">
					{DISK_TYPE_CHOICES.map((value) => (
						<Pressable
							key={value ?? "automatic"}
							accessibilityRole="button"
							accessibilityState={{ selected: value === chosen, disabled: setClass.isPending }}
							disabled={setClass.isPending}
							onPress={() => void choose(value)}
							className={`rounded-md border px-3 py-2 ${
								value === chosen ? "bg-accent/10 border-accent/30" : "bg-app-box border-app-line active:bg-app-hover"
							}`}
						>
							<Text className={value === chosen ? "text-link text-sm" : "text-ink text-sm"}>
								{value ? DISK_TYPE_LABELS[value] : "Automatic"}
							</Text>
						</Pressable>
					))}
				</View>
			)}
		</View>
	);
}
