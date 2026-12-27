import { LocalizedText as Text } from "../i18n/LocalizedText";
import React, { useRef, useState } from "react";
import { KeyboardAvoidingView, View, Modal, Pressable, ScrollView, TextInput, Alert, ActivityIndicator } from "react-native";
import { useSafeAreaInsets } from "react-native-safe-area-context";
import { useCoreQuery, useCoreAction, useWingDriveClient } from "../client";
import { useTranslation } from "react-i18next";
import { useSidebarStore } from "../stores";
import { QueryError } from "./QueryError";
import { displayName } from "../utils/defaultNames";
import { useColors } from "../theme/AppTheme";

interface LibrarySwitcherPanelProps {
	isOpen: boolean;
	onClose: () => void;
}

export function LibrarySwitcherPanel({
	isOpen,
	onClose,
}: LibrarySwitcherPanelProps) {
	const colors = useColors();
	const { t } = useTranslation("common");
	const insets = useSafeAreaInsets();
	const client = useWingDriveClient();
	const { currentLibraryId, setCurrentLibrary: setStoreLibrary } =
		useSidebarStore();
	const [showCreateForm, setShowCreateForm] = useState(false);
	const [newLibraryName, setNewLibraryName] = useState("");

	const creating = useRef(false);

	const { data: libraries, error, refetch } = useCoreQuery("libraries.list", {
		include_stats: false,
	});

	// The core lists libraries in no fixed order. Two of the same name keep their order by id.
	const sorted = [...(Array.isArray(libraries) ? libraries : [])].sort(
		(a, b) => displayName(a.name, t).localeCompare(displayName(b.name, t)) || a.id.localeCompare(b.id),
	);

	const createLibrary = useCoreAction("libraries.create");
	const deleteLibrary = useCoreAction("libraries.delete");

	const handleSelectLibrary = (libraryId: string) => {
		setStoreLibrary(libraryId);
		client.setCurrentLibrary(libraryId);
		onClose();
	};

	const handleCreateLibrary = async () => {
		if (!newLibraryName.trim() || creating.current) return;
		creating.current = true;
		const selectionAtStart = client.getCurrentLibraryId();

		try {
			const result = await createLibrary.mutateAsync({
				name: newLibraryName,
				path: null,
			});

			setNewLibraryName("");
			setShowCreateForm(false);
			refetch();

			// Keep a library chosen while this request was running.
			if (result?.library_id && client.getCurrentLibraryId() === selectionAtStart) {
				handleSelectLibrary(result.library_id);
			}
		} catch {
			Alert.alert(t("Error"), t("Failed to create library"));
		} finally {
			creating.current = false;
		}
	};

	const handleDeleteLibrary = (libraryId: string, libraryName: string) => {
		Alert.alert(
			t("Delete Library"),
			t("Are you sure you want to delete {{name}}? This action cannot be undone.", { name: libraryName }),
			[
				{ text: t("Cancel"), style: "cancel" },
				{
					text: t("Delete"),
					style: "destructive",
					onPress: async () => {
						try {
							await deleteLibrary.mutateAsync({ library_id: libraryId, delete_data: true });
							refetch();

							// If deleted library was selected, switch to first available
							if (libraryId === currentLibraryId) {
								const remaining = sorted.filter((lib) => lib.id !== libraryId);
								if (remaining.length > 0) {
									handleSelectLibrary(remaining[0].id);
								} else {
									setStoreLibrary(null);
									client.setCurrentLibrary(null);
								}
							}
						} catch {
							Alert.alert(t("Error"), t("Failed to delete library"));
						}
					},
				},
			]
		);
	};

	if (!isOpen) return null;

	return (
		<Modal
			visible={isOpen}
			animationType="slide"
			transparent
			onRequestClose={onClose}
		>
			<KeyboardAvoidingView behavior="padding" className="flex-1 bg-black/50">
				<View
					className="flex-1 bg-app-box rounded-t-3xl overflow-hidden"
					style={{ marginTop: insets.top + 40 }}
				>
					{/* Header */}
					<View className="px-6 py-4 border-b border-app-line">
						<View className="flex-row items-center justify-between">
							<View>
								<Text className="text-lg font-semibold text-ink">
									Libraries
								</Text>
								<Text className="text-xs text-ink-dull mt-0.5">
									Switch or manage your libraries
								</Text>
							</View>
							<Pressable
								accessibilityRole="button"
								accessibilityLabel={t("Close")}
								hitSlop={8}
								onPress={onClose}
								className="p-2 active:bg-app-hover rounded-lg"
							>
								<Text className="text-ink-dull text-xl">✕</Text>
							</Pressable>
						</View>
					</View>

					{/* Content */}
					<ScrollView
						className="flex-1"
						keyboardShouldPersistTaps="handled"
						contentContainerStyle={{
							padding: 16,
							paddingBottom: insets.bottom + 16,
						}}
					>
						{error && <QueryError error={error} onRetry={() => void refetch()} />}
						{/* Libraries List */}
						<View className="gap-2 mb-4">
							{sorted.map((lib) => (
								<View
									key={lib.id}
									className={`flex-row items-center p-4 rounded-lg border ${
										currentLibraryId === lib.id
											? "bg-accent/10 border-accent/30"
											: "bg-app-dark-box border-app-line"
									}`}
								>
									<Pressable
										accessibilityRole="button"
										onPress={() => handleSelectLibrary(lib.id)}
										className="flex-1"
									>
										<Text
											className={`font-semibold text-base ${
												currentLibraryId === lib.id ? "text-link" : "text-ink"
											}`}
										>
											{displayName(lib.name, t)}
										</Text>
										{/* A library shared from another device can carry the same name as a local one. */}
										<Text className="text-xs text-ink-faint mt-0.5">
											{lib.id.slice(0, 8)}
										</Text>
										{currentLibraryId === lib.id && (
											<Text className="text-xs text-link mt-1">
												✓ Currently active
											</Text>
										)}
									</Pressable>
									{/* Beside the row, not in it: iOS hides what is inside a button from VoiceOver. */}
									{currentLibraryId !== lib.id && (
										<Pressable
											accessibilityRole="button"
											accessibilityLabel={t("Delete {{name}}", { name: displayName(lib.name, t) })}
											onPress={() => handleDeleteLibrary(lib.id, lib.name)}
											className="p-2 active:bg-app-hover rounded-lg ml-2"
										>
											<Text className="text-status-error text-lg">🗑</Text>
										</Pressable>
									)}
								</View>
							))}
						</View>

						{/* Create Library Section */}
						{!showCreateForm ? (
							<Pressable
								accessibilityRole="button"
								onPress={() => setShowCreateForm(true)}
								className="flex-row items-center justify-center gap-2 p-4 border-2 border-dashed border-accent rounded-lg bg-accent/5 active:bg-accent/10"
							>
								<Text className="text-link text-xl">+</Text>
								<Text className="text-link font-medium">
									Create New Library
								</Text>
							</Pressable>
						) : (
							<View className="p-4 bg-app-dark-box border border-app-line rounded-lg gap-4">
								<View>
									<Text className="text-sm font-medium text-ink mb-2">
										Library Name
									</Text>
									<TextInput
										defaultValue={newLibraryName}
										onChangeText={setNewLibraryName}
										placeholder={t("My Photos")}
										placeholderTextColor={colors.ink.faint}
										className="px-4 py-3 bg-sidebar-box border border-sidebar-line rounded-lg text-ink"
										autoFocus
									/>
								</View>

								<View className="flex-row gap-3">
									<Pressable
										accessibilityRole="button"
										onPress={() => {
											setShowCreateForm(false);
											setNewLibraryName("");
										}}
										className="flex-1 px-4 py-2.5 bg-app-box border border-app-line rounded-lg active:bg-app-hover"
									>
										<Text className="text-ink-dull font-medium text-center">
											Cancel
										</Text>
									</Pressable>
									<Pressable
										accessibilityRole="button"
										onPress={handleCreateLibrary}
										disabled={
											!newLibraryName.trim() ||
											createLibrary.isPending
										}
										className={`flex-1 flex-row items-center justify-center gap-2 px-4 py-2.5 rounded-lg ${
											!newLibraryName.trim() ||
											createLibrary.isPending
												? "bg-accent/50"
												: "bg-accent active:bg-accent/90"
										}`}
									>
										{createLibrary.isPending && (
											<ActivityIndicator
												size="small"
												color={colors.accent.ink}
											/>
										)}
										<Text className="text-accent-ink font-medium">
											{createLibrary.isPending
												? "Creating..."
												: "Create"}
										</Text>
									</Pressable>
								</View>
							</View>
						)}
					</ScrollView>
				</View>
			</KeyboardAvoidingView>
		</Modal>
	);
}
