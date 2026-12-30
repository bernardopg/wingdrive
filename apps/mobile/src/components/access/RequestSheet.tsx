import { useState } from "react";
import { ActivityIndicator, ScrollView, Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { useQueryClient } from "@tanstack/react-query";
import type { AccessQuestion, AccessRequest } from "@wingdrive/ts-client/generated/types";
import { useCoreAction } from "../../client";
import { useColors } from "../../theme/AppTheme";
import { displayName } from "../../utils/defaultNames";
import { QuestionsBehind, WideButton } from "../QuestionSheet";
import { StatusIndicator } from "../StatusIndicator";
import { Hint, LibraryCode } from "./AccessParts";
import { describeProblem, libraryState, roleText } from "./accessLogic";
import { refreshAccess, refreshRequests, useLibraryAccess } from "./useAccess";

type ManagerQuestion = Extract<AccessQuestion, { type: "manager" }>;
type LibraryQuestion = Extract<AccessQuestion, { type: "library" }>;
/** A question that is answered with yes or no. What a device may see is answered with `DeviceChoice`. */
export type YesNoRequest = AccessRequest & { question: ManagerQuestion | LibraryQuestion };

/**
 * Asks whether another device may manage a library, or put one on this phone.
 *
 * After a yes to a manager it stays and shows what the library says now, because the manager still
 * has to let this phone in.
 */
export function RequestSheet({
	request,
	onAnswer,
	onClose,
}: {
	request: YesNoRequest;
	/** The answer is on its way */
	onAnswer: () => void;
	/** Put aside without an answer, or answered and read */
	onClose: () => void;
}) {
	const { t } = useTranslation("common");
	const queryClient = useQueryClient();
	const { mutateAsync } = useCoreAction("access.answer_request");
	const [answering, setAnswering] = useState<"accept" | "refuse" | null>(null);
	const [error, setError] = useState<string | null>(null);
	const [accepted, setAccepted] = useState(false);
	const { question, device_name: name } = request;
	const library = displayName(question.library_name, t);

	const answer = async (accept: boolean) => {
		if (answering) return;
		setAnswering(accept ? "accept" : "refuse");
		setError(null);
		onAnswer();
		try {
			await mutateAsync({ request_id: request.id, accept });
			// Awaited, so that the next question comes only when this one is off the list.
			await refreshRequests(queryClient);
			if (accept) setAccepted(true);
			else onClose();
		} catch (reason) {
			setError(t(describeProblem(reason)));
		} finally {
			setAnswering(null);
			void refreshAccess(queryClient);
		}
	};

	if (accepted) {
		return question.type === "manager" ? (
			<ManagerAccepted question={question} onDone={onClose} />
		) : (
			<>
				<Text accessibilityRole="header" accessibilityLiveRegion="polite" className="text-ink text-lg font-semibold mb-2">
					{t("{{library}} is on this phone now", { library })}
				</Text>
				<Hint>{t("Its files show up here as {{name}} sends the list.", { name })}</Hint>
				<View className="pt-3">
					<WideButton label={t("Done")} variant="accent" onPress={onClose} />
				</View>
			</>
		);
	}

	return (
		<>
			<ScrollView>
				<Text accessibilityRole="header" className="text-ink text-lg font-semibold">
					{question.type === "manager"
						? t("{{name}} wants to manage this library", { name })
						: t("{{name}} wants to put a library on this phone", { name })}
				</Text>
				<Text className="text-ink text-xl font-bold mt-1 mb-2">{library}</Text>
				{question.type === "manager" ? (
					<>
						<Text className="text-ink">
							{t("Open this library in the settings of {{name}}. Accept only when it shows the same digits:", { name })}
						</Text>
						<LibraryCode code={question.code} />
						{question.replaces && (
							<View className="py-1.5">
								<StatusIndicator
									severity="warning"
									size={18}
									label={t("Another device manages this library so far. {{name}} takes its place when you accept.", { name })}
								/>
							</View>
						)}
						<Hint>{t("{{name}} then decides which devices may use this library.", { name })}</Hint>
						<Hint>{t("Your files stay readable on this phone. Changes travel after the answer.")}</Hint>
						<Hint>
							{t("If {{name}} breaks or is lost, the access stays as it is and nobody can change it.", { name })}
						</Hint>
					</>
				) : (
					<>
						<Hint>{t("Another device introduced {{name}}. Accept only when you know it.", { name })}</Hint>
						<Hint>{t("This phone gets a copy of the library. {{name}} sees nothing of your own libraries.", { name })}</Hint>
					</>
				)}
			</ScrollView>
			<View className="pt-3 gap-2">
				{error && (
					<Text accessibilityRole="alert" className="text-status-error">
						{error}
					</Text>
				)}
				<WideButton
					label={t("Accept")}
					variant="accent"
					busy={answering === "accept"}
					disabled={answering === "refuse"}
					onPress={() => void answer(true)}
				/>
				<WideButton
					label={t("Refuse")}
					busy={answering === "refuse"}
					disabled={answering === "accept"}
					onPress={() => void answer(false)}
				/>
				<WideButton label={t("Decide later")} variant="plain" disabled={!!answering} onPress={onClose} />
				<QuestionsBehind />
			</View>
		</>
	);
}

/** What the library says after this phone accepted its manager. It follows the core while it is open. */
function ManagerAccepted({ question, onDone }: { question: ManagerQuestion; onDone: () => void }) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const { data, error } = useLibraryAccess(question.library_id);
	const own = data?.devices.find((device) => device.this_device);
	const name = data?.manager_name ?? "";
	return (
		<>
			<ScrollView>
				<Text accessibilityRole="header" className="text-ink text-lg font-semibold mb-2">
					{displayName(data?.library_name ?? question.library_name, t)}
				</Text>
				{error ? (
					<Text accessibilityRole="alert" className="text-ink">{t(describeProblem(error))}</Text>
				) : !data ? (
					<ActivityIndicator color={colors.link} />
				) : (
					<View accessibilityLiveRegion="polite">
						<Text className="text-ink">
							{data.manager_name == null
								? t("Nobody manages this library yet")
								: t("{{name}} manages this library", { name })}
						</Text>
						{own?.role && (
							<Text className="text-ink mt-1">{`${t("This phone")}: ${t(roleText(own.role))}`}</Text>
						)}
						{libraryState(data) === "unconfirmed" ? (
							<Hint>
								{t("{{name}} still has to confirm this phone. Changes travel after that, and your files stay readable here.", {
									name,
								})}
							</Hint>
						) : (
							own?.role && <Hint>{t("Changes travel between the devices again. The first time can take a while.")}</Hint>
						)}
					</View>
				)}
			</ScrollView>
			<View className="pt-3">
				<WideButton label={t("Done")} variant="accent" onPress={onDone} />
			</View>
		</>
	);
}
