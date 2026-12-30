import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { Clock } from "phosphor-react-native";
import type { LibraryAccess } from "@wingdrive/ts-client/generated/types";
import { useColors } from "../../theme/AppTheme";
import { SettingsLink } from "../primitive";
import type { SettingsRowProps } from "../primitive/SettingsRow";
import type { Message } from "../wingdrop/wingdropLogic";
import { libraryState } from "./accessLogic";
import { useAccessRequests, useLibraryAccess } from "./useAccess";
import { libraryAccessHref } from "./WaitingEntry";

function stateMessage(access: LibraryAccess): Message {
	const name = access.manager_name ?? "";
	switch (libraryState(access)) {
		case "alone":
			return { key: "Only this phone has this library." };
		case "unnamed":
			return { key: "Waiting for your answer" };
		case "unconfirmed":
			return name ? { key: "Waiting for {{name}}", values: { name } } : { key: "Waiting for another device" };
		case "here":
			return { key: "This phone manages this library" };
		case "there":
			return name ? { key: "{{name}} manages this library", values: { name } } : { key: "Another device manages this library" };
	}
}

/** The way from the settings of a library to who may use it. It says when the library waits. */
export function LibraryAccessLink({ libraryId, ...row }: { libraryId: string } & Pick<SettingsRowProps, "isFirst" | "isLast">) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const { data } = useLibraryAccess(libraryId);
	const { data: requests } = useAccessRequests();
	const asked = requests?.some(({ question }) => question.type === "manager" && question.library_id === libraryId);
	const state = data && libraryState(data);
	const waits = asked || state === "unnamed" || state === "unconfirmed";
	const message: Message | undefined = asked ? { key: "Waiting for your answer" } : data && stateMessage(data);
	return (
		<SettingsLink
			{...row}
			icon={waits ? <Clock size={24} color={colors.link} weight="fill" /> : undefined}
			label="Who may use this library"
			description={message && t(message.key, { ...message.values })}
			onPress={() => router.push(libraryAccessHref(libraryId))}
		/>
	);
}
