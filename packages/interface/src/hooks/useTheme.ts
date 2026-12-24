import { createContext, useContext, useEffect, useSyncExternalStore } from 'react';
import { toLightIcon } from '@wingdrive/assets/util';
import { useCoreQuery, useWingDriveClient } from '../contexts/WingDriveContext';
import { applyLanguage } from '../i18n';
import { applyTheme, readColors } from '../theme/apply';
import { type IconColors, subscribeTints, tintedIcon, tintVersion } from '../theme/iconTint';
import { DEFAULT_THEME } from '../theme/themes';

export { applyTheme, themePreviewClass } from '../theme/apply';

export function useTheme() {
	const client = useWingDriveClient();
	const { data: config, refetch } = useCoreQuery({ type: 'config.app.get', input: null as any });

	// Apply theme on mount and when config changes
	useEffect(() => {
		const theme = config?.preferences?.theme || DEFAULT_THEME;
		applyTheme(theme, config?.preferences?.custom_themes);
	}, [config?.preferences?.theme, config?.preferences?.custom_themes]);

	useEffect(() => {
		applyLanguage(config?.preferences?.language || 'en');
	}, [config?.preferences?.language]);

	// Listen for config change events from Rust (following useJobs pattern)
	useEffect(() => {
		if (!client) return;

		console.log('[useTheme] Setting up ConfigChanged subscription');
		let unsubscribe: (() => void) | undefined;
		let isCancelled = false;

		const handleEvent = (event: any) => {
			if ('ConfigChanged' in event) {
				console.log('[useTheme] Received ConfigChanged event:', event.ConfigChanged);
				const configEvent = event.ConfigChanged;
				if (['theme', 'custom_themes', 'language'].includes(configEvent?.field)) {
					// Refetch config; the effects above apply the new theme and language
					refetch();
				}
			}
		};

		const filter = {
			event_types: ['ConfigChanged']
		};

		client.subscribeFiltered(filter, handleEvent).then((unsub) => {
			console.log('[useTheme] ConfigChanged subscription created');
			if (isCancelled) {
				console.log('[useTheme] Subscription was cancelled during setup, cleaning up');
				unsub();
			} else {
				unsubscribe = unsub;
			}
		});

		return () => {
			console.log('[useTheme] Cleaning up ConfigChanged subscription');
			isCancelled = true;
			unsubscribe?.();
		};
	}, [client]);

	// Listen for system theme changes when theme is set to "system"
	useEffect(() => {
		const theme = config?.preferences?.theme || DEFAULT_THEME;

		if (theme !== 'system') return;

		const mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');

		const handleChange = (e: MediaQueryListEvent) => {
			const resolvedTheme = e.matches ? 'dark' : 'light';
			applyTheme(resolvedTheme);
		};

		mediaQuery.addEventListener('change', handleChange);

		return () => mediaQuery.removeEventListener('change', handleChange);
	}, [config?.preferences?.theme]);
}

interface ActiveTheme {
	isDark: boolean;
	icons: Partial<IconColors>;
}

function readActiveTheme(): ActiveTheme {
	if (typeof document === 'undefined') return DARK;
	// Themes are CSS classes (some switch with the system scheme), so measure the
	// resolved app background instead of mapping theme ids to light or dark.
	const probe = document.createElement('div');
	probe.style.cssText = 'position:absolute;visibility:hidden;background:var(--color-app)';
	document.body.appendChild(probe);
	const [r = 0, g = 0, b = 0] = (getComputedStyle(probe).backgroundColor.match(/[\d.]+/g) ?? []).map(Number);
	probe.remove();
	return {
		isDark: 0.2126 * r + 0.7152 * g + 0.0722 * b < 128,
		icons: readColors(document.documentElement) as Partial<IconColors>
	};
}

const DARK: ActiveTheme = { isDark: true, icons: {} };

// Measured once per theme change, not per render: Explorer renders hundreds of icons
let activeCache: ActiveTheme | null = null;
const getActiveTheme = () => (activeCache ??= readActiveTheme());

function subscribeTheme(notify: () => void) {
	const onChange = () => {
		activeCache = readActiveTheme();
		notify();
	};
	const observer = new MutationObserver(onChange);
	// The class is the built-in theme and the style holds the colors of a custom one
	observer.observe(document.documentElement, {attributes: true, attributeFilter: ['class', 'style']});
	const media = window.matchMedia('(prefers-color-scheme: dark)');
	media.addEventListener('change', onChange);
	return () => {
		observer.disconnect();
		media.removeEventListener('change', onChange);
	};
}

/** Gives a preview its own colors instead of those of the window. */
export const ThemePreviewContext = createContext<ActiveTheme | null>(null);

function useActiveTheme() {
	const active = useSyncExternalStore(subscribeTheme, getActiveTheme, () => DARK);
	return useContext(ThemePreviewContext) ?? active;
}

/** Whether the active theme has a dark background; follows theme and system changes. */
export function useIsDarkTheme() {
	return useActiveTheme().isDark;
}

/** Picks the light variant of an icon URL when the active theme is light, in the icon colors of the theme. */
export function useThemedIcon() {
	const { isDark, icons } = useActiveTheme();
	useSyncExternalStore(subscribeTints, tintVersion, tintVersion);
	return (url: string) => tintedIcon(isDark ? url : toLightIcon(url), icons);
}
