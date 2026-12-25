import { useEffect, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useTranslation } from "react-i18next";
import type { WingdropOffer } from "@wingdrive/ts-client";
import { PaperPlaneTilt } from "phosphor-react-native";
import { formatBytes } from "../../utils/formatBytes";
import { filesMessage, lastSegment } from "./wingdropLogic";
import { useColors } from "../../theme/AppTheme";

const SHOWN_ITEMS = 5;

/** Asks whether to accept the files a paired device offers. */
export function WingdropOfferSheet({
	offer,
	destination,
	onAnswer,
	onLater,
}: {
	offer: WingdropOffer;
	/** Folder that receives the files; undefined until the settings are read */
	destination?: string;
	/** Rejects when the answer did not reach the core; the offer can then be answered again */
	onAnswer: (accept: boolean) => Promise<void>;
	onLater: () => void;
}) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const insets = useSafeAreaInsets();
	const [answering, setAnswering] = useState<"accept" | "decline" | null>(null);
	const [error, setError] = useState<string | null>(null);

	const answer = async (accept: boolean) => {
		if (answering) return;
		setAnswering(accept ? "accept" : "decline");
		setError(null);
		try {
			await onAnswer(accept);
		} catch (reason) {
			setError(reason instanceof Error ? reason.message : String(reason));
			setAnswering(null);
		}
	};

	const files = filesMessage(offer.file_count);
	const hidden = offer.items.length - SHOWN_ITEMS;
	return (
		// Only the buttons answer: a stray tap on the backdrop must not decline the files.
		<View className="flex-1 bg-black/60 justify-end" accessibilityViewIsModal>
			<View
				className="bg-app-box border-t border-app-line rounded-t-2xl px-5 pt-5 max-h-[85%]"
				style={{ paddingBottom: insets.bottom + 12 }}
			>
				<View className="flex-row items-center gap-3 mb-2">
					<PaperPlaneTilt size={24} color={colors.link} weight="fill" />
					<Text accessibilityRole="header" className="flex-1 text-ink text-lg font-semibold">
						{t("{{name}} wants to send you files", { name: offer.from_device_name })}
					</Text>
				</View>
				<Text className="text-ink-dull mb-3">
					{`${t(files.key, { ...files.values })} · ${formatBytes(offer.total_bytes)}`}
				</Text>
				<ScrollView className="bg-app-dark-box border border-app-line rounded-xl px-3 py-2 mb-3">
					{offer.items.slice(0, SHOWN_ITEMS).map((item, index) => (
						<View key={`${index}:${item.name}`} className="flex-row justify-between gap-3 py-1">
							<Text className="flex-1 text-ink" numberOfLines={1}>
								{item.is_dir ? `${item.name}/` : item.name}
							</Text>
							<Text className="text-ink-dull">{formatBytes(item.size)}</Text>
						</View>
					))}
					{hidden > 0 && (
						<Text className="text-ink-dull py-1">
							{hidden === 1 ? t("and 1 more item") : t("and {{count}} more items", { count: hidden })}
						</Text>
					)}
				</ScrollView>
				{destination && (
					<Text className="text-ink-dull text-sm">{t("Saved in {{folder}}", { folder: lastSegment(destination) })}</Text>
				)}
				<TimeLeft until={offer.expires_at} className="mb-3" />
				{error && (
					<Text accessibilityRole="alert" className="text-status-error mb-3">
						{error}
					</Text>
				)}
				<View className="flex-row gap-3">
					<AnswerButton
						label={t("Decline")}
						busy={answering === "decline"}
						disabled={!!answering}
						className="bg-app-button border border-app-line"
						textClassName="text-ink"
						onPress={() => void answer(false)}
					/>
					<AnswerButton
						label={t("Accept")}
						busy={answering === "accept"}
						disabled={!!answering}
						className="bg-accent"
						textClassName="text-accent-ink"
						onPress={() => void answer(true)}
					/>
				</View>
				<Pressable
					accessibilityRole="button"
					disabled={!!answering}
					onPress={onLater}
					className="min-h-[48px] items-center justify-center mt-1"
				>
					<Text className="text-ink-dull">{t("Decide later")}</Text>
				</Pressable>
			</View>
		</View>
	);
}

/** Time left to answer. The offer ends on its own after it. */
export function TimeLeft({ until, className = "" }: { until: string; className?: string }) {
	const { t } = useTranslation("common");
	const [now, setNow] = useState(() => Date.now());
	useEffect(() => {
		const timer = setInterval(() => setNow(Date.now()), 1000);
		return () => clearInterval(timer);
	}, []);
	const seconds = Math.max(0, Math.ceil((Date.parse(until) - now) / 1000));
	if (Number.isNaN(seconds)) return null;
	const time = `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
	return <Text className={`text-ink-dull text-sm ${className}`}>{t("Time left to answer: {{time}}", { time })}</Text>;
}

function AnswerButton({
	label,
	busy,
	disabled,
	className,
	textClassName,
	onPress,
}: {
	label: string;
	busy: boolean;
	disabled: boolean;
	className: string;
	textClassName: string;
	onPress: () => void;
}) {
	const colors = useColors();
	return (
		<Pressable
			accessibilityRole="button"
			accessibilityLabel={label}
			accessibilityState={{ busy, disabled }}
			disabled={disabled}
			onPress={onPress}
			className={`flex-1 min-h-[48px] items-center justify-center rounded-xl ${className} ${disabled ? "opacity-60" : ""}`}
		>
			{busy ? <ActivityIndicator color={colors.accent.ink} /> : <Text className={`${textClassName} text-base font-medium`}>{label}</Text>}
		</Pressable>
	);
}
