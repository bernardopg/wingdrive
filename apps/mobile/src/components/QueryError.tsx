import { Text, View } from "react-native";
import { useTranslation } from "react-i18next";
import { Button } from "./primitive/Button";

export function QueryError({ error, onRetry }: { error: Error; onRetry?: () => void }) {
	const { t } = useTranslation("common");

	return (
		<View className="items-center gap-3 px-4 py-3">
			<Text accessibilityRole="alert" className="text-ink-dull text-center">
				{error.message || t("Error")}
			</Text>
			{onRetry && <Button onPress={onRetry}>{t("Retry")}</Button>}
		</View>
	);
}
