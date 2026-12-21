import { create } from 'zustand';
import { persist } from 'zustand/middleware';

import type {DirectorySortBy, MediaSortBy, SortDirection} from '../generated/types';

type SortBy = DirectorySortBy | MediaSortBy;

interface SortPreferencesStore {
	preferences: Record<string, SortBy>;
	directions: Record<string, SortDirection | null>;
	getPreferences: (pathKey: string) => SortBy | undefined;
	setPreferences: (pathKey: string, sortBy: SortBy, direction?: SortDirection | null) => void;
}

export const useSortPreferencesStore = create<SortPreferencesStore>()(
	persist(
		(set, get) => ({
			preferences: {},
			directions: {},
			getPreferences: (pathKey) => {
				return get().preferences[pathKey];
			},
			setPreferences: (pathKey, sortBy, direction = null) =>
				set((state) => ({
					directions: {...state.directions, [pathKey]: direction},
					preferences: {
						...state.preferences,
						[pathKey]: sortBy,
					},
				})),
		}),
		{
			name: 'wingdrive-sort-preferences',
		}
	)
);
