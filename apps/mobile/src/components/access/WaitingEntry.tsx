import { Clock } from "phosphor-react-native";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { useAccessStore } from "../../stores/access";
import { useColors } from "../../theme/AppTheme";
import { displayName } from "../../utils/defaultNames";
import { SettingsGroup, SettingsLink } from "../primitive";
import { waitingMessage, waitsHere } from "./accessLogic";
import { useWaiting } from "./useAccess";

export const libraryAccessHref = (id: string) => ({ pathname: "/library-access" as const, params: { id } });
export const deviceAccessHref = (id: string) => ({ pathname: "/device-access" as const, params: { id } });

/**
 * One entry for everything that waits, or nothing. It opens the questions of other devices one after
 * the other, and then the libraries.
 */
export function WaitingEntry() {
	const { t } = useTranslation("common");
	const router = useRouter();
	const colors = useColors();
	const waiting = useWaiting();
	const [first] = waiting;
	if (!first) return null;

	const message = waitingMessage(first, (library) => displayName(library, t));
	const more = waiting.length - 1;
	const open = () => {
		const { ask, review } = useAccessStore.getState();
		const requests = waiting.flatMap((item) => (item.kind === "request" ? [item.request] : []));
		if (requests.length > 0) {
			ask(requests.filter(({ question }) => question.type === "look").map((request) => request.device_id));
			review(requests.map((request) => request.id));
		} else if (first.kind === "library") {
			router.push(libraryAccessHref(first.access.library_id));
		}
	};
	return (
		<SettingsGroup>
			<SettingsLink
				icon={<Clock size={24} color={colors.link} weight="fill" />}
				label={waitsHere(waiting) ? "Waiting for your answer" : "Waiting for another device"}
				description={[t(message.key, { ...message.values }), more > 0 && t("and {{count}} more", { count: more })]
					.filter(Boolean)
					.join(" ")}
				accessibilityRole="button"
				onPress={open}
			/>
		</SettingsGroup>
	);
}
