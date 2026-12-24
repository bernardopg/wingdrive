import { LocalizedText as Text } from "../../i18n/LocalizedText";
import React, { useState, useMemo } from "react";
import { View, ActivityIndicator } from "react-native";
import { useTranslation } from "react-i18next";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useLocalSearchParams, useRouter } from "expo-router";
import { useExplorerFiles } from "./hooks/useExplorerFiles";
import { useFileActions } from "./hooks/useFileActions";
import { PasteBar } from "./components/PasteBar";
import { ListView } from "./views/ListView";
import { GridView } from "./views/GridView";
import { useNormalizedQuery } from "../../client";
import { QueryError } from "../../components/QueryError";
import { GlassButton } from "../../components/GlassButton";
import { GlassContextMenu } from "../../components/GlassContextMenu";
import { SearchToolbar } from "../../components/SearchToolbar";
import { StorageAccessCard } from "../../components/StorageAccessCard";
import { useSearchStore } from "./context/SearchContext";
import { List, ArrowLeft, FolderPlus, MapPin } from "phosphor-react-native";
import { fileDisplayName, type File } from "@wingdrive/ts-client";

import { explorerParams, explorerPath, explorerPathHref, explorerTitle } from "./explorerRoute";
import { useColors } from "../../theme/AppTheme";

type ViewMode = "list" | "grid";

export function ExplorerScreen() {
	const colors = useColors();
	const insets = useSafeAreaInsets();
	const { t } = useTranslation("common");
	const router = useRouter();
	const searchParams = useLocalSearchParams<{
		type?: string;
		path?: string;
		view?: string;
		id?: string;
		title?: string;
	}>();
	const [viewMode, setViewMode] = useState<ViewMode>("list");
	const { isSearchMode, query } = useSearchStore();

	const params = useMemo(() => explorerParams(searchParams), [searchParams]);

	// Fetch files
	const { files, isLoading, error, refetch } = useExplorerFiles(params);
	const fileActions = useFileActions();
	const currentFolder = useMemo(() => explorerPath(params), [params]);
	const handleFileLongPress = (file: File) => {
		if (fileActions.hasActions(file)) fileActions.showActions(file);
	};

	// Devices listed in the library, to explain an empty device view.
	const { data: libraryDevices } = useNormalizedQuery({
		query: "devices.list",
		input: { include_offline: true, include_details: false, show_paired: true },
		resourceType: "device",
		enabled: params?.type === "view" && params.view === "device",
	});
	const viewedDevice =
		params?.type === "view" && params.view === "device"
			? libraryDevices?.find((device) => device.id === params.id)
			: undefined;
	// An empty device view means missing storage access on this phone, or a
	// device that shares no folders with this library (MOB-017).
	const libraryViewEmpty =
		params?.type === "view" && params.view === "favorites" ? (
			<Text className="text-ink-dull text-center px-8">
				Files marked as favorite on any device of this library show up here.
			</Text>
		) : params?.type === "view" && params.view === "recents" ? (
			<Text className="text-ink-dull text-center px-8">
				Files indexed recently in this library show up here.
			</Text>
		) : undefined;
	const emptyState = libraryViewEmpty ?? (viewedDevice ? (
		viewedDevice.is_current ? (
			<View className="px-6 w-full">
				<StorageAccessCard />
				<Text className="text-ink-dull text-center">No items</Text>
			</View>
		) : (
			<Text className="text-ink-dull text-center px-8">
				This device shares no folders with this library yet. Add a location on it to browse its files here.
			</Text>
		)
	) : undefined);

	// Fetch device for path display
	const { data: devices } = useNormalizedQuery({
		query: "devices.list",
		input: {
			include_offline: true,
			include_details: false,
			show_paired: true,
		},
		resourceType: "device",
		enabled: params?.type === "path",
	});

	const title = explorerTitle(params, searchParams.title, devices);

	const handleFilePress = (file: File) => {
		// If it's a directory, navigate into it
		if (file.kind === "Directory") {
			router.push(explorerPathHref(file.wing_path, fileDisplayName(file)));
			return;
		}
		// Files of this phone open in the app the user picks; there is no built-in preview yet.
		if (!fileActions.openIfLocal(file) && fileActions.hasActions(file)) {
			fileActions.showActions(file);
		}
	};

	return (
		<View className="flex-1 bg-app">
			{/* Header */}
			<View
				className="bg-app-box border-b border-app-line"
				style={{ paddingTop: insets.top }}
			>
				<View className="flex-row items-center gap-2 px-4 h-14">
					{/* Back button */}
					<GlassButton
						accessibilityLabel={t("Go back")}
						onPress={() => router.back()}
						icon={
							<ArrowLeft size={20} color={colors.symbol.DEFAULT} weight="bold" />
						}
					/>

					<Text
						className="flex-1 text-ink font-semibold text-lg text-center"
						numberOfLines={1}
					>
						{title}
					</Text>

					{/* View mode menu */}
					<GlassContextMenu
						items={[
							...(currentFolder && fileActions.canCreateIn(currentFolder)
								? [
										{
											label: "New Folder",
											onPress: () => fileActions.newFolder(currentFolder),
											icon: <FolderPlus size={20} color={colors.symbol.DEFAULT} weight="bold" />,
										},
									]
								: []),
							...(currentFolder && fileActions.canAddLocation(currentFolder)
								? [
										{
											label: "Add as Location",
											onPress: () => fileActions.addAsLocation(currentFolder, title),
											icon: <MapPin size={20} color={colors.symbol.DEFAULT} weight="bold" />,
										},
									]
								: []),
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
								icon={
									<Text className="text-ink-dull" style={{ fontSize: 18 }}>
										⋯
									</Text>
								}
							/>
						}
					/>
				</View>

				{/* Search Toolbar */}
				{isSearchMode && query.length >= 2 && <SearchToolbar />}
			</View>

			{/* Content */}
			{error ? (
				<QueryError error={error} onRetry={() => void refetch()} />
			) : isLoading ? (
				<View className="flex-1 items-center justify-center">
					<ActivityIndicator size="large" color={colors.link} />
				</View>
			) : (
				<>
					{viewMode === "list" ? (
						<ListView
							files={files}
							onFilePress={handleFilePress}
							onFileLongPress={handleFileLongPress}
							localPathOf={fileActions.localPathOf}
							emptyState={emptyState}
						/>
					) : (
						<GridView
							files={files}
							onFilePress={handleFilePress}
							onFileLongPress={handleFileLongPress}
							localPathOf={fileActions.localPathOf}
							emptyState={emptyState}
						/>
					)}
				</>
			)}
			{fileActions.clipboard.mode && fileActions.clipboard.items.length > 0 && (
				<PasteBar
					mode={fileActions.clipboard.mode}
					items={fileActions.clipboard.items}
					blocker={fileActions.pasteBlockerIn(currentFolder)}
					pending={!!fileActions.clipboard.pendingPaths}
					onPaste={() => currentFolder && fileActions.paste(currentFolder)}
					onCancel={fileActions.clipboard.clear}
				/>
			)}
			{fileActions.element}
		</View>
	);
}
