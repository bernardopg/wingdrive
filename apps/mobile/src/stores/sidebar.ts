import { create } from "zustand";
import { persist, createJSONStorage } from "zustand/middleware";
import { asyncStorageAdapter } from "./storage";

interface SidebarStore {
	// Current library selection
	currentLibraryId: string | null;
	setCurrentLibrary: (id: string | null) => void;

	// Collapsed section groups
	collapsedGroups: string[];
	isGroupCollapsed: (groupId: string) => boolean;
	toggleGroup: (groupId: string) => void;

	// Drawer state
	isDrawerOpen: boolean;
	setDrawerOpen: (open: boolean) => void;
}

export const useSidebarStore = create<SidebarStore>()(
	persist(
		(set, get) => ({
			currentLibraryId: null,
			setCurrentLibrary: (id) => set({ currentLibraryId: id }),

			collapsedGroups: [],
			isGroupCollapsed: (groupId) =>
				get().collapsedGroups.includes(groupId),
			toggleGroup: (groupId) =>
				set((state) => {
					const isCollapsed = state.collapsedGroups.includes(groupId);
					return {
						collapsedGroups: isCollapsed
							? state.collapsedGroups.filter(
									(id) => id !== groupId,
								)
							: [...state.collapsedGroups, groupId],
					};
				}),

			isDrawerOpen: false,
			setDrawerOpen: (open) => set({ isDrawerOpen: open }),
		}),
		{
			name: "wingdrive-sidebar",
			storage: createJSONStorage(() => asyncStorageAdapter),
			partialize: (state) => ({
				currentLibraryId: state.currentLibraryId,
				collapsedGroups: state.collapsedGroups,
			}),
		},
	),
);
