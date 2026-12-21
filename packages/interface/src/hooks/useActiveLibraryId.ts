import {useSyncExternalStore} from 'react';
import {useWingDriveClient} from '../contexts/WingDriveContext';

export function useActiveLibraryId() {
	const client = useWingDriveClient();
	const active = () => client.getCurrentLibraryId();
	return useSyncExternalStore(
		(notify) => {
			client.on('library-changed', notify);
			return () => client.off('library-changed', notify);
		},
		active,
		active
	);
}
