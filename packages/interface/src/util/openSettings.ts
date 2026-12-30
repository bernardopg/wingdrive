import type {Platform} from '../contexts/PlatformContext';
import type {SettingsPage} from '../routes/settings';

/** Opens a page of the settings: a window of its own on the desktop, a tab in the browser. */
export async function openSettings(platform: Platform, page: SettingsPage): Promise<void> {
	if (platform.showWindow) await platform.showWindow({type: 'Settings', page});
	else window.open(`/settings/${page}`, '_blank');
}
