import {useQueryClient} from '@tanstack/react-query';
import {useEffect} from 'react';

import {usePlatform} from '../../contexts/PlatformContext';
import {useCoreQuery} from '../../contexts/WingDriveContext';
import {useEvent} from '../../hooks/useEvent';
import {useNotificationSettings} from '../../hooks/useNotificationSettings';
import {i18n} from '../../i18n';
import {adapterUpdatesFrom, buildAdapterUpdateNotification} from './adapterUpdateNotification';

/**
 * Shows the daemon's adapter update announcements as desktop notifications, refreshes the
 * store listing behind the update badges, and keeps the tray entry in step with the count.
 * Mounted once, in the main window.
 */
export function AdapterUpdateNotifier() {
	const platform = usePlatform();
	const queryClient = useQueryClient();
	const {data: store} = useCoreQuery({type: 'adapters.store.list', input: {}});
	const {enabled} = useNotificationSettings();
	const updates = store?.updates ?? 0;

	useEvent('AdapterUpdatesAvailable', (event) => {
		const payload = adapterUpdatesFrom(event);
		if (!payload) return;
		void queryClient.invalidateQueries({queryKey: ['adapters.store.list']});
		const request = buildAdapterUpdateNotification(payload, (key, options) =>
			i18n.t(`common:${key}`, options ?? {})
		);
		if (request && enabled && platform.showDesktopNotification) {
			platform.showDesktopNotification(request).catch(() => {});
		}
	});

	useEffect(() => {
		if (!platform.setTrayUpdates) return;
		const label = updates > 0 ? i18n.t('common:adapterUpdates.tray', {count: updates}) : null;
		platform.setTrayUpdates(label).catch(() => {});
	}, [platform, updates]);

	return null;
}
