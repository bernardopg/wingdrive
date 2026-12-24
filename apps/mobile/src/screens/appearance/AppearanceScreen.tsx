import { Alert, Pressable, Text, View } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter } from "expo-router";
import { useTranslation } from "react-i18next";
import * as DocumentPicker from "expo-document-picker";
import { File } from "expo-file-system";
import { ArrowLeft, CheckCircle, Trash } from "phosphor-react-native";
import type { CustomTheme } from "@wingdrive/ts-client";
import { readThemeFile, type ThemeFileError } from "../../../../../packages/interface/src/theme/themeFile";
import { useCoreAction, useCoreQuery } from "../../client";
import { SettingsGroup, SettingsLink, SettingsList, SettingsRow } from "../../components/primitive";
import { useColors } from "../../theme/AppTheme";
import { customPreference, DEFAULT_THEME, paletteOf, PHONE_THEMES, type Colors, type Scheme } from "../../theme/palette";

const THEME_LABELS = {
	dark: "WingDrive Dark",
	light: "WingDrive Light",
	system: "System default",
} satisfies Record<(typeof PHONE_THEMES)[number], string>;

const FILE_ERRORS = {
	size: "This file is too large to be a theme.",
	format: "This file is not a WingDrive theme.",
	version: "This theme needs a newer version of WingDrive.",
	name: "The theme in this file has no valid name.",
	color: "This file has a color that WingDrive does not know.",
} satisfies Record<ThemeFileError, string>;

/** The colors that tell themes apart: background, box, accent, symbols and text. With two palettes, half of each. */
function Swatch({ palettes }: { palettes: Colors[] }) {
	return (
		<View className="flex-row overflow-hidden rounded-lg border border-app-line" style={{ width: 64, height: 36 }}>
			{palettes.map(({ app, accent, symbol, ink }, half) => (
				<View
					key={half}
					className="flex-1 flex-row items-center justify-center gap-1"
					style={{ backgroundColor: app.DEFAULT }}
				>
					{(palettes.length > 1
						? [accent.DEFAULT, ink.DEFAULT]
						: [app.box, accent.DEFAULT, symbol.DEFAULT, ink.DEFAULT]
					).map((color, index) => (
						<View key={index} style={{ width: 9, height: 18, borderRadius: 3, backgroundColor: color }} />
					))}
				</View>
			))}
		</View>
	);
}

/** The theme of this phone. A paired device keeps its own. */
export function AppearanceScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const appConfig = useCoreQuery("config.app.get", null);
	const refresh = { onSuccess: () => appConfig.refetch() };
	const updateApp = useCoreAction("config.app.update", refresh);
	const saveTheme = useCoreAction("config.themes.save", refresh);
	const deleteTheme = useCoreAction("config.themes.delete", refresh);

	const preferences = appConfig.data?.preferences;
	const custom = preferences?.custom_themes ?? [];
	const choices = [...PHONE_THEMES, ...custom.map((theme) => customPreference(theme.id))];
	// The phone draws a theme that it does not have in WingDrive Dark.
	const active = preferences && (choices.includes(preferences.theme) ? preferences.theme : DEFAULT_THEME);
	const busy = !preferences || updateApp.isPending || saveTheme.isPending || deleteTheme.isPending;

	const showError = (error: unknown) =>
		Alert.alert(t("Error"), error instanceof Error ? error.message : String(error));
	const select = (theme: string) => updateApp.mutate({ theme }, { onError: showError });

	const importTheme = async () => {
		try {
			const picked = await DocumentPicker.getDocumentAsync({ copyToCacheDirectory: true });
			if (picked.canceled || !picked.assets[0]) return;
			const file = new File(picked.assets[0].uri);
			const result = readThemeFile(await file.text());
			file.delete();
			if ("error" in result) {
				Alert.alert(t("Could not import the theme"), t(FILE_ERRORS[result.error]));
				return;
			}
			const { name, base, colors } = result.theme;
			saveTheme.mutate({ name, base, colors: colors as CustomTheme["colors"], activate: true }, { onError: showError });
		} catch (error) {
			showError(error);
		}
	};

	const confirmDelete = ({ id, name }: CustomTheme) =>
		Alert.alert(t("Delete the theme “{{name}}”?", { name }), t("This cannot be undone."), [
			{ text: t("Cancel"), style: "cancel" },
			{ text: t("Delete"), style: "destructive", onPress: () => deleteTheme.mutate({ id }, { onError: showError }) },
		]);

	const goBack = () => (router.canGoBack() ? router.back() : router.replace("/settings"));

	// The chosen theme hides the mode of the phone from the app, so the system default shows both.
	const schemes: Scheme[] = ["dark", "light"];
	const palettes = (theme: string) =>
		(theme === "system" ? schemes : schemes.slice(0, 1)).map((scheme) => paletteOf(theme, custom, scheme).colors);

	const choice = (theme: string, label: string, onDelete?: () => void) => (
		<SettingsRow
			key={theme}
			label={label}
			icon={<Swatch palettes={palettes(theme)} />}
			accessibilityRole="radio"
			accessibilityLabel={onDelete ? label : t(label)}
			accessibilityState={{ checked: active === theme, disabled: busy }}
			disabled={busy}
			onPress={() => select(theme)}
			trailing={
				<View className="flex-row items-center gap-2">
					{onDelete && (
						<Pressable
							accessibilityRole="button"
							accessibilityLabel={t("Delete {{name}}", { name: label })}
							disabled={busy}
							onPress={onDelete}
							className="min-h-[48px] min-w-[48px] items-center justify-center"
						>
							<Trash size={20} color={colors.symbol.DEFAULT} />
						</Pressable>
					)}
					<View className="w-6">
						{active === theme && <CheckCircle size={24} color={colors.link} weight="fill" />}
					</View>
				</View>
			}
		/>
	);

	return (
		<View className="flex-1 bg-app" style={{ paddingTop: insets.top }}>
			<View className="flex-row items-center gap-2 px-2 border-b border-app-line">
				<Pressable
					accessibilityRole="button"
					accessibilityLabel={t("Go back")}
					onPress={goBack}
					className="min-h-[48px] min-w-[48px] items-center justify-center"
				>
					<ArrowLeft size={22} color={colors.ink.DEFAULT} weight="bold" />
				</Pressable>
				<Text accessibilityRole="header" numberOfLines={1} className="flex-1 text-ink text-xl font-semibold">
					{t("Appearance")}
				</Text>
			</View>
			<SettingsList contentContainerStyle={{ paddingBottom: insets.bottom + 100 }}>
				<SettingsGroup header="Theme" footer="System default follows the light or dark mode of the phone.">
					{PHONE_THEMES.map((theme) => choice(theme, THEME_LABELS[theme]))}
				</SettingsGroup>
				<SettingsGroup
					header="My themes"
					footer="Make a theme in WingDrive on a computer, export it and open the file here."
				>
					{[
						...custom.map((theme) => choice(customPreference(theme.id), theme.name, () => confirmDelete(theme))),
						<SettingsLink key="import" label="Import a theme file" disabled={busy} onPress={() => void importTheme()} />,
					]}
				</SettingsGroup>
			</SettingsList>
		</View>
	);
}
