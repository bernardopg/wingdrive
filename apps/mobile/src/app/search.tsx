import { LocalizedText as Text } from "../i18n/LocalizedText";
import React, { useState, useEffect, useRef, useCallback } from "react";
import { View, Platform, ActivityIndicator } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useRouter, useFocusEffect } from "expo-router";
import { GlassSearchBar } from "../components/GlassSearchBar";
import { SourceSearchResults } from "../components/SourceSearchResults";
import { useLibraryQuery } from "../client";
import { SearchToolbar } from "../components/SearchToolbar";
import { ListView } from "../screens/explorer/views/ListView";
import { GridView } from "../screens/explorer/views/GridView";
import { QueryError } from "../components/QueryError";
import { GlassButton } from "../components/GlassButton";
import { useSearchStore } from "../screens/explorer/context/SearchContext";
import { fileDisplayName, useSearchFiles } from "@wingdrive/ts-client";
import { explorerPathHref } from "../screens/explorer/explorerRoute";
import { useFileActions } from "../screens/explorer/hooks/useFileActions";
import type { File } from "@wingdrive/ts-client";
import type { TextInputInstance } from "react-native";
import { useTranslation } from "react-i18next";
import { X } from "phosphor-react-native";
import { useColors } from "../theme/AppTheme";

/** Source hits one search asks for, across every source. */
const SOURCE_HIT_LIMIT = 30;

type SearchViewMode = "list" | "grid";

export default function SearchScreen() {
	const colors = useColors();
	const { t } = useTranslation("common");
	const router = useRouter();
	const insets = useSafeAreaInsets();
	const searchInputRef = useRef<TextInputInstance>(null);
	const [viewMode, setViewMode] = useState<SearchViewMode>("list");

	const { query, isSearchMode, enterSearchMode, exitSearchMode, setSearchQuery } =
		useSearchStore();
	const fileActions = useFileActions();

	// Fetch search results
	const { files, isLoading, error } = useSearchFiles({
		query,
		scope: "library",
		enabled: isSearchMode && query.length >= 2,
	});

	const searching = isSearchMode && query.length >= 2;
	const { data: found } = useLibraryQuery(
		"sources.search",
		{ query, source_id: null, limit: SOURCE_HIT_LIMIT },
		{ enabled: searching },
	);
	const sourceMatches = searching && found?.hits.length ? found.hits.length : 0;

	// Auto-focus search input on mount
	useEffect(() => {
		// Focus input after a short delay
		const timer = setTimeout(() => {
			searchInputRef.current?.focus();
		}, 100);
		return () => clearTimeout(timer);
	}, []);

	// Exit search mode when screen loses focus (user navigated away)
	useFocusEffect(
		React.useCallback(() => {
			return () => {
				// Always exit search mode when leaving the search screen
				exitSearchMode();
			};
		}, [exitSearchMode])
	);

	const handleSearchChange = useCallback((value: string) => {
		// Update query in store immediately so TextInput shows what user types
		setSearchQuery(value);

		if (value.length === 0) {
			// Exit search mode when query is cleared, but keep the screen open
			// User can manually navigate back if they want to leave
			exitSearchMode();
		} else {
			// Enter search mode when user starts typing
			// The actual search query execution is handled by useSearchFiles which checks query.length >= 2
			enterSearchMode(value);
		}
	}, [setSearchQuery, exitSearchMode, enterSearchMode]);


	const handleFilePress = (file: File) => {
		if (file.kind === "Directory") {
			// Leaving for the folder ends the search.
			exitSearchMode();
			router.push(explorerPathHref(file.wing_path, fileDisplayName(file)));
			return;
		}
		// The results stay: the file opens in another app, as in the Explorer, or offers
		// its actions when it is not on this phone.
		if (!fileActions.openIfLocal(file) && fileActions.hasActions(file)) {
			fileActions.showActions(file);
		}
	};

	const handleFileLongPress = (file: File) => {
		if (fileActions.hasActions(file)) fileActions.showActions(file);
	};

	return (
		<View className="flex-1 bg-app">
			{/* Header */}
			<View
				className="bg-app-box border-b border-app-line"
				style={{ paddingTop: Platform.OS === "ios" ? 18 : insets.top + 8 }}
			>
				<View className="px-4 pb-3 flex-row items-center gap-3">
					<View className="flex-1">
						<GlassSearchBar
							ref={searchInputRef}
							value={query}
							onChange={handleSearchChange}
							editable={true}
							autoFocus
						/>
					</View>
					<GlassButton
						onPress={() => router.back()}
						icon={<X size={20} color={colors.symbol.DEFAULT} weight="bold" />}
					/>
				</View>

				{/* Search Toolbar */}
				{isSearchMode && query.length >= 2 && (
					<SearchToolbar viewMode={viewMode} setViewMode={setViewMode} showScopes={false} />
				)}
			</View>

			{/* Content */}
			{searching && found && <SourceSearchResults found={found} />}
			{isSearchMode && query.length < 2 ? (
				<View className="flex-1 items-center justify-center p-8">
					<Text className="text-ink-dull text-sm text-center">
						{t("Type at least 2 characters to search")}
					</Text>
				</View>
			) : isLoading ? (
				<View className="flex-1 items-center justify-center">
					<ActivityIndicator size="large" color={colors.link} />
				</View>
			) : error ? (
				<QueryError error={error} />
			) : files.length === 0 && query.length >= 2 ? (
				<View className="flex-1 items-center justify-center p-8">
					<Text className="text-ink-dull text-sm text-center">
						{sourceMatches > 0
							? t("No files match")
							: t("No results found for {{query}}", { query })}
					</Text>
				</View>
			) : (
				<>
					{viewMode === "list" ? (
						<ListView
							files={files}
							onFilePress={handleFilePress}
							onFileLongPress={handleFileLongPress}
							localPathOf={fileActions.localPathOf}
						/>
					) : (
						<GridView
							files={files}
							onFilePress={handleFilePress}
							onFileLongPress={handleFileLongPress}
							localPathOf={fileActions.localPathOf}
						/>
					)}
				</>
			)}
			{fileActions.element}
		</View>
	);
}
