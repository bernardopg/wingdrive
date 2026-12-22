import { Alert } from "react-native";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import type { WingdropConfigOutput, WingdropPeer } from "@wingdrive/ts-client";
import { useCoreAction } from "../../client";
import { SettingsToggle } from "../primitive";
import { lastSegment } from "./wingdropLogic";
import { PEERS_QUERY_KEY } from "./useWingdropIncoming";

/**
 * Accepts every drop of one device without asking. Off until the person turns it on here: the other
 * device cannot change it. The switch always shows what the core stored, also after a failed change.
 */
export function TrustToggle({
	peer,
	config,
	...row
}: {
	peer: WingdropPeer;
	config: Pick<WingdropConfigOutput, "enabled" | "auto_accept" | "effective_destination"> | undefined;
	isFirst?: boolean;
	isLast?: boolean;
}) {
	const { t } = useTranslation("common");
	const queryClient = useQueryClient();
	const { mutateAsync, isPending } = useCoreAction("network.wingdrop.trust");

	const change = async (auto_accept: boolean) => {
		try {
			await mutateAsync({ device_id: peer.device_id, auto_accept });
		} catch (error) {
			Alert.alert(t("Could not change automatic receiving"), error instanceof Error ? error.message : String(error));
		} finally {
			await queryClient.invalidateQueries({ queryKey: PEERS_QUERY_KEY });
		}
	};

	const onValueChange = (value: boolean) => {
		if (!config?.enabled || config.auto_accept || isPending) return;
		if (!value) {
			void change(false);
			return;
		}
		Alert.alert(
			t("Accept files automatically?"),
			t(
				"Anyone using {{name}} can save files in {{folder}} without asking. Turn this off in the device profile to require approval again.",
				{ name: peer.device_name, folder: lastSegment(config.effective_destination) },
			),
			[
				{ text: t("Cancel"), style: "cancel" },
				{ text: t("Turn on"), onPress: () => void change(true) },
			],
		);
	};

	const disabled = config?.enabled === false;
	const everyone = config?.auto_accept === true;
	return (
		<SettingsToggle
			{...row}
			label="Accept files automatically"
			description={
				disabled
					? "Receiving with Wingdrop is off in Settings"
					: everyone
						? "On for every paired device in Settings"
						: "Save files from this device without asking"
			}
			value={!disabled && (everyone || peer.auto_accept)}
			disabled={!config || disabled || everyone || isPending}
			onValueChange={onValueChange}
		/>
	);
}
