import { useTranslation } from "react-i18next";
import { LocalizedText as Text } from "../i18n/LocalizedText";
import type React from "react";
import { View, Pressable } from "react-native";
import { FunnelSimple, List } from "phosphor-react-native";
import { useSearchStore } from "../screens/explorer/context/SearchContext";
import type { SearchScope } from "../screens/explorer/context/SearchContext";
import { GlassButton } from "./GlassButton";
import { GlassContextMenu } from "./GlassContextMenu";
import { useColors } from "../theme/AppTheme";

interface ScopeButtonProps {
	active: boolean;
	onPress: () => void;
	children: React.ReactNode;
}

function ScopeButton({ active, onPress, children }: ScopeButtonProps) {
	return (
		<Pressable
			accessibilityRole="button"
			onPress={onPress}
			className={`px-3 py-1.5 rounded-md ${
				active ? "bg-accent" : "bg-app-box/30"
			}`}
		>
			<Text
				className={`text-xs font-medium ${
					active ? "text-accent-ink" : "text-ink-dull"
				}`}
			>
				{children}
			</Text>
		</Pressable>
	);
}

interface SearchToolbarProps {
	showScopes?: boolean;
	viewMode?: "list" | "grid";
	setViewMode?: (mode: "list" | "grid") => void;
}

export function SearchToolbar({ viewMode, setViewMode, showScopes = true }: SearchToolbarProps = {}) {
	const { t } = useTranslation("common");
	const colors = useColors();
	const { scope, setSearchScope } = useSearchStore();

	const handleScopeChange = (newScope: SearchScope) => {
		setSearchScope(newScope);
	};

	return (
		<View className="flex-row items-center gap-3 px-4 py-2 border-b border-app-line bg-app-box/50">
			{showScopes && (
				<>
					<View className="flex-row items-center gap-2">
						<Text className="text-xs font-medium text-ink-dull">Search in:</Text>
						<View className="flex-row items-center gap-1">
							<ScopeButton
								active={scope === "folder"}
								onPress={() => handleScopeChange("folder")}
							>
								This Folder
							</ScopeButton>
							<ScopeButton
								active={scope === "location"}
								onPress={() => handleScopeChange("location")}
							>
								Location
							</ScopeButton>
							<ScopeButton
								active={scope === "library"}
								onPress={() => handleScopeChange("library")}
							>
								Library
							</ScopeButton>
						</View>
					</View>

					<View className="h-4 w-px bg-app-line" />
				</>
			)}
			<View className="flex-1" />

			{viewMode && setViewMode && (
				<GlassContextMenu
					items={[
						{
							label: "List View",
							onPress: () => setViewMode("list"),
							icon: (
								<List
									size={20}
									color={
										viewMode === "list"
											? colors.symbol.active
											: colors.symbol.DEFAULT
									}
									weight="bold"
								/>
							),
							active: viewMode === "list",
						},
						{
							label: "Grid View",
							onPress: () => setViewMode("grid"),
							icon: (
								<Text
									style={{
										fontSize: 20,
										color:
											viewMode === "grid"
												? colors.symbol.active
												: colors.symbol.DEFAULT,
									}}
								>
									⊞
								</Text>
							),
							active: viewMode === "grid",
						},
					]}
					trigger={
						<GlassButton
							accessibilityLabel={t("View options")}
							icon={
								<Text className="text-ink-dull" style={{ fontSize: 18 }}>
									⋯
								</Text>
							}
							size={32}
						/>
					}
				/>
			)}

			<GlassButton
				icon={
					<FunnelSimple size={18} color={colors.symbol.DEFAULT} weight="bold" />
				}
				size={32}
			/>

		</View>
	);
}
