import { useQueryClient } from '@tanstack/react-query';
import { useCoreQuery } from '../contexts/WingDriveContext';
import { useEvent } from './useEvent';

/**
 * Hook to get all libraries using auto-generated types
 *
 * The daemon also opens libraries that no window asked for: one that another
 * process had, or one that appeared in the libraries folder. Without the event
 * an empty list stayed empty until the window got the focus again.
 */
export function useLibraries(includeStats = false) {
	const queryClient = useQueryClient();
	useEvent('LibraryOpened', () => {
		// Settings and the switcher ask with other inputs, so every list is stale.
		void queryClient.invalidateQueries({ queryKey: ['libraries.list'] });
	});

	return useCoreQuery({
		type: 'libraries.list',
		input: {
			include_stats: includeStats,
		},
	});
}
