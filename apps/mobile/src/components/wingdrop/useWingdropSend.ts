import { useCallback } from "react";
import { Alert, Platform } from "react-native";
import { useTranslation } from "react-i18next";
import type { WingPath } from "@wingdrive/ts-client";
import { useLibraryAction } from "../../client";
import { useWingdropStore } from "../../stores/wingdrop";
import { discardStage, pickFiles } from "./pickedFiles";

export interface SendTarget {
	id: string;
	name: string;
}

/** iOS cannot present the document picker while a sheet is still closing. */
const SHEET_CLOSE_MS = 500;

/** The core resolves the slug "local" to this device. */
export function localFile(path: string): WingPath {
	return { Physical: { device_slug: "local", path } };
}

/** Sends files to a paired device. The transfer is followed through its job. */
export function useWingdropSend() {
	const { t } = useTranslation("common");
	const { mutateAsync } = useLibraryAction("network.wingdrop.send");

	const send = useCallback(
		async (target: SendTarget, paths: WingPath[], stage?: string) => {
			try {
				const receipt = await mutateAsync({ device_id: target.id, paths });
				useWingdropStore.getState().trackSend(receipt.id, {
					deviceId: target.id,
					deviceName: target.name,
					fileCount: paths.length,
					stage,
					startedAt: Date.now(),
				});
			} catch (error) {
				if (stage) discardStage(stage);
				Alert.alert(
					t("Could not send to {{name}}", { name: target.name }),
					error instanceof Error ? error.message : String(error),
				);
			}
		},
		[mutateAsync, t],
	);

	const pickAndSend = useCallback(
		async (target: SendTarget, { fromSheet = false }: { fromSheet?: boolean } = {}) => {
			if (fromSheet && Platform.OS === "ios") {
				await new Promise((resolve) => setTimeout(resolve, SHEET_CLOSE_MS));
			}
			let picked;
			try {
				picked = await pickFiles();
			} catch (error) {
				Alert.alert(t("Could not read the files"), error instanceof Error ? error.message : String(error));
				return;
			}
			if (picked) await send(target, picked.paths.map(localFile), picked.stage);
		},
		[send, t],
	);

	return { send, pickAndSend };
}
