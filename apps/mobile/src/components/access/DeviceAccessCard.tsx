import { Text, View } from "react-native";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import { Clock } from "phosphor-react-native";
import { useColors } from "../../theme/AppTheme";
import { Card } from "../primitive";
import { WideButton } from "../QuestionSheet";
import { AccessProblem } from "./AccessProblem";
import { answerMessage, answerOf } from "./accessLogic";
import { LibraryAccessRow } from "./DeviceChoice";
import { useDevicesAccess } from "./useAccess";
import { deviceAccessHref } from "./WaitingEntry";

/** Libraries on the page of a device. The page scrolls as a whole, so the full list has a screen of its own. */
const SHOWN = 5;

/** What a paired device may see: the answer, the libraries with their role, and the way to change it. */
export function DeviceAccessCard({ deviceId }: { deviceId: string }) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const { data, error, refetch } = useDevicesAccess();
	const access = data?.find((device) => device.device_id === deviceId);
	if (data && !access) return null;
	const waits = !!access && answerOf(access) === null;
	const libraries = access?.libraries.filter((library) => library.role) ?? [];
	const more = libraries.length - SHOWN;

	return (
		<Card className="mb-6 gap-1">
			<Text accessibilityRole="header" className="text-ink font-semibold">
				{t("What may this device see?")}
			</Text>
			{access ? (
				<>
					<View className="flex-row items-center gap-2 mb-1">
						{waits && <Clock size={18} color={colors.link} weight="fill" />}
						<Text className={`flex-1 ${waits ? "text-link" : "text-ink"}`}>{t(answerMessage(access))}</Text>
					</View>
					{waits && access.introduced && (
						<Text className="text-ink-dull text-sm">
							{t("Another device introduced it. It sees nothing before you answer.")}
						</Text>
					)}
					{libraries.length === 0 && !(waits && access.introduced) && (
						<Text className="text-ink-dull text-sm">{t("It sees no library now.")}</Text>
					)}
					{libraries.slice(0, SHOWN).map((library) => (
						<LibraryAccessRow key={library.library_id} library={library} />
					))}
					{more > 0 && <Text className="text-ink-dull text-sm py-1">{t("and {{count}} more", { count: more })}</Text>}
					<View className="mt-2">
						<WideButton
							label={t(waits ? "Choose what it sees" : "Change")}
							onPress={() => router.push(deviceAccessHref(deviceId))}
						/>
					</View>
				</>
			) : error ? (
				<AccessProblem error={error} onRetry={() => void refetch()} />
			) : (
				<Text className="text-ink-dull">{t("Loading")}</Text>
			)}
		</Card>
	);
}
