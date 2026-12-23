import {sounds} from '@wingdrive/assets/sounds';
import {
	categoryAlert,
	notificationSettings,
	type NotificationCategory,
	type NotificationSettings
} from '@wingdrive/ts-client';
import {useCallback, useContext, useEffect, useMemo, useRef} from 'react';

import {
	alertOnce,
	isWindowFocused,
	type DesktopNotificationRequest
} from '../components/JobManager/jobNotification';
import {PlatformContext} from '../contexts/PlatformContext';
import {useCoreQuery} from '../contexts/WingDriveContext';
import {useEvent} from './useEvent';

/**
 * This device's notification and sound settings. They change in the Settings window, which has
 * its own query cache, so the daemon's `ConfigChanged` event reloads them here.
 */
export function useNotificationSettings(): NotificationSettings {
	const {data, refetch} = useCoreQuery({type: 'config.app.get', input: null});
	useEvent('ConfigChanged', (event) => {
		const field = (event as {ConfigChanged?: {field?: string}}).ConfigChanged?.field;
		if (field?.startsWith('notifications_')) void refetch();
	});
	return useMemo(() => notificationSettings(data?.notifications), [data?.notifications]);
}

/** Plays a sound of the interface itself, unless the person turned those off. */
export function useInterfaceSound(): (name: 'pairing' | 'splat' | 'splatTrigger') => void {
	const settings = useNotificationSettings();
	const allowed = useRef(true);
	useEffect(() => {
		allowed.current = settings.sounds && settings.interface_sounds;
	}, [settings.sounds, settings.interface_sounds]);
	return useCallback((name) => {
		if (allowed.current) sounds[name]();
	}, []);
}

/**
 * Announces something other than a finished job, such as a Wingdrop offer, under the switches
 * of its category. `key` names the event, so several windows announce it once.
 */
export function useAnnounce(): (
	category: NotificationCategory,
	key: string,
	request: DesktopNotificationRequest
) => void {
	const settings = useNotificationSettings();
	const platform = useContext(PlatformContext);
	const latest = useRef({settings, platform});
	useEffect(() => {
		latest.current = {settings, platform};
	}, [settings, platform]);
	return useCallback((category, key, request) => {
		const {settings, platform} = latest.current;
		const focused = isWindowFocused();
		const alert = categoryAlert(settings, category, focused);
		alertOnce(key, focused, () => {
			if (alert.notify) {
				platform?.showDesktopNotification?.({...request, silent: true}).catch(() => {});
			}
			if (alert.sound) sounds.jobDone();
		});
	}, []);
}
