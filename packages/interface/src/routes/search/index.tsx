import {useEffect} from 'react';
import {ExplorerView, useExplorer} from '../explorer';

/**
 * Search over the whole library, for places without a folder to search in, such as the Overview.
 *
 * It is the regular ExplorerView in search mode, as recents and favorites are, so the results keep
 * the views, the filters and the file commands of the explorer.
 */
export function LibrarySearch() {
	const {mode, enterSearchMode, exitSearchMode} = useExplorer();

	useEffect(() => {
		enterSearchMode('', 'library');
		return exitSearchMode;
	}, [enterSearchMode, exitSearchMode]);

	return mode.type === 'search' ? <ExplorerView searchPage /> : null;
}
