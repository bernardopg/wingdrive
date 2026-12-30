import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {describe, expect, it, mock} from 'bun:test';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';
import {act, type ReactElement} from 'react';
import {renderToStaticMarkup} from 'react-dom/server';

import type {WingdropFolder} from '@wingdrive/ts-client';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register({url: 'http://localhost/'});
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT = true;

const mutation = {mutateAsync: mock(async (_patch: unknown) => ({success: true})), isPending: false};
const appConfig = {
	preferences: {theme: 'dark', language: 'en'},
	job_logging: {enabled: true, include_debug: false},
	log_level: 'info',
	telemetry_enabled: true
};
let configAvailable = true;
const libraryConfig = {
	generate_thumbnails: true,
	thumbnail_quality: 85,
	enable_ai_tagging: false,
	sync_enabled: true,
	encryption_enabled: false,
	auto_track_system_volumes: true,
	auto_track_external_volumes: false
};

let wingdropFolder: WingdropFolder | null = null;

// Bun module mocks leak into other test files, so keep the real exports and override only these
const actualContext = await import('../../contexts/WingDriveContext');
mock.module('../../contexts/WingDriveContext', () => ({
	...actualContext,
	useCoreQuery: ({type}: {type: string}) => ({
		data: type === 'network.status' ? {running: false} : type === 'core.status' ? {wingdrop: wingdropFolder} : type === 'network.wingdrop.peers' ? [] : appConfig,
		refetch: () => {}
	}),
	useCoreMutation: () => mutation,
	useLibraryQuery: () => ({data: configAvailable ? libraryConfig : undefined, refetch: () => {}, isLoading: false}),
	useLibraryMutation: () => mutation,
	useWingDriveClient: () => ({
		getCurrentLibraryId: () => 'library',
		on: () => {},
		off: () => {},
		subscribeFiltered: async () => () => {}
	})
}));

const actualPlatform = await import('../../contexts/PlatformContext');
mock.module('../../contexts/PlatformContext', () => ({
	...actualPlatform,
	usePlatform: () => ({platform: 'web', openLink: () => {}})
}));

mock.module('@wingdrive/assets/images', () => ({WingDriveLogo: 'logo.svg'}));
const {createRoot} = await import('react-dom/client');
const {Settings} = await import('../../routes/settings');
const {LibrarySettings} = await import('./LibrarySettings');
const {AppearanceSettings} = await import('./AppearanceSettings');
const {PrivacySettings} = await import('./PrivacySettings');
const {AdvancedSettings} = await import('./AdvancedSettings');
const {AboutSettings} = await import('./AboutSettings');
const {ServicesSettings} = await import('./ServicesSettings');
const {i18n} = await import('../../i18n');

function render(element: ReactElement) {
	return renderToStaticMarkup(
		<QueryClientProvider client={new QueryClient()}>{element}</QueryClientProvider>
	);
}

describe('settings pages only offer settings with an effect', () => {
	it('library settings drop thumbnail, AI, sync and encryption switches', () => {
		const html = render(<LibrarySettings />);
		for (const text of ['Encryption', 'Sync Enabled', 'AI Tagging', 'Thumbnail Quality', 'Generate Thumbnails']) {
			expect(html).not.toContain(text);
		}
		expect(html).toContain('System Volumes');
		expect(html).toContain('External Volumes');
	});

	it('services offer automatic mounting of removable drives, off with volume monitoring', () => {
		const config = appConfig as Record<string, unknown>;
		const services = {
			networking_enabled: true,
			volume_monitoring_enabled: true,
			fs_watcher_enabled: true,
			recovery_enabled: true,
			statistics_listener_enabled: true,
			auto_mount_removable: true
		};
		const autoMountSwitch = (html: string) => {
			const row = html.slice(html.indexOf('Mount removable drives automatically'));
			return row.slice(row.indexOf('role="switch"') - 200, row.indexOf('role="switch"') + 200);
		};
		try {
			config.services = services;
			let html = render(<ServicesSettings />);
			expect(html).toContain('Mount removable drives automatically');
			expect(html).toContain('Recover missed changes');
			expect(html).toContain('Mount USB drives and SD cards as soon as they are plugged in');
			expect(autoMountSwitch(html)).not.toContain('disabled');
			expect(html).toContain('Network transport');
			expect(html).not.toContain('Tailscale peers');
			config.services = {...services, network_transport: 'tailscale', tailscale_peers: ['100.64.0.2']};
			const tailnet = render(<ServicesSettings />);
			expect(tailnet).toContain('Tailscale peers');
			expect(tailnet).toContain('100.64.0.2');
			expect(tailnet).toContain('Relay only');
			expect(tailnet).toContain('Networking is offline');
			config.services = {...services, recovery_enabled: undefined};
			const legacy = render(<ServicesSettings />).split('Recover missed changes')[1];
			expect(legacy.split('</button>')[0]).toContain('disabled');
			expect(legacy.split('</button>')[0]).toContain('aria-checked="false"');
			config.services = {...services, volume_monitoring_enabled: false};
			html = render(<ServicesSettings />);
			expect(autoMountSwitch(html)).toContain('disabled');
		} finally {
			delete config.services;
		}
	});

	it('says whether the folder for received files can take them', () => {
		const config = appConfig as Record<string, unknown>;
		config.services = {networking_enabled: true};
		const page = (folder: Partial<WingdropFolder> | null) => {
			wingdropFolder = folder && {
				path: '/data/Wingdrop', source: 'environment', state: 'ready', free_bytes: 5 * 1024 ** 3, lost_with_container: false, ...folder
			};
			return render(<ServicesSettings />);
		};
		try {
			const ready = page({});
			expect(ready).toMatch(/\/data\/Wingdrop: 5(\.0+)? GB free/);
			expect(ready).not.toContain('is inside the container');
			expect(page({free_bytes: null})).not.toContain('/data/Wingdrop');
			expect(page({state: 'low_space', free_bytes: 1024 ** 2})).toMatch(/Only 1(\.0+)? MB left in \/data\/Wingdrop/);
			expect(page({state: 'not_writable'})).toContain('WingDrive cannot write to /data/Wingdrop, so offers are refused.');
			expect(page({lost_with_container: true})).toContain('/data/Wingdrop is inside the container.');
			expect(page(null)).not.toContain('/data/Wingdrop');
		} finally {
			wingdropFolder = null;
			delete config.services;
		}
	});

	it('offers a retry instead of editable defaults when library settings fail to load', () => {
		configAvailable = false;
		try {
			const html = render(<LibrarySettings />);
			expect(html).toContain('Could not load settings.');
			expect(html).toContain('Try again');
			expect(html).not.toContain('role="switch"');
		} finally {
			configAvailable = true;
		}
	});

	it('saves transport and peer changes independently in Portuguese', async () => {
		const config = appConfig as Record<string, unknown>;
		const host = document.createElement('div');
		const root = createRoot(host);
		const language = i18n.language;
		const client = new QueryClient();
		const show = async (mode: string) => {
			config.services = {networking_enabled: true, network_transport: mode, tailscale_peers: []};
			await act(async () => root.render(
				<QueryClientProvider client={client}><ServicesSettings /></QueryClientProvider>
			));
		};
		try {
			await i18n.changeLanguage('pt');
			await show('auto');
			const select = host.querySelector('select')!;
			expect(host.querySelector(`label[for="${select.id}"]`)?.textContent).toBe('Transporte de rede');
			await act(async () => {
				select.value = 'tailscale';
				select.dispatchEvent(new window.Event('change', {bubbles: true}));
			});
			expect(mutation.mutateAsync).toHaveBeenLastCalledWith({network_transport: 'tailscale'});
			await show('tailscale');
			const form = host.querySelector('form')!;
			const input = form.querySelector('input')!;
			await act(async () => {
				const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value')!.set!;
				setter.call(input, '100.64.0.1, 100.64.0.1, 100.64.0.2');
				input.dispatchEvent(new window.Event('input', {bubbles: true}));
			});
			await act(async () => {
				form.dispatchEvent(new window.Event('submit', {bubbles: true, cancelable: true}));
			});
			expect(mutation.mutateAsync).toHaveBeenLastCalledWith({tailscale_peers: ['100.64.0.1', '100.64.0.2']});
		} finally {
			await act(async () => root.unmount());
			await i18n.changeLanguage(language);
			delete config.services;
			mutation.mutateAsync.mockClear();
		}
	});

	it('appearance offers the language picker', () => {
		const html = render(<AppearanceSettings />);
		expect(html).toContain('<select');
		expect(html).toContain('Português (Brasil)');
	});

	it('privacy states that nothing is collected', () => {
		const html = render(<PrivacySettings />);
		expect(html).not.toContain('type="checkbox"');
		expect(html).toContain('does not collect usage data');
	});

	it('advanced keeps only the debug log switch', () => {
		const html = render(<AdvancedSettings />);
		expect(html).not.toContain('Daemon Log Level');
		expect(html).not.toContain('Enable Job Logging');
		expect(html).toContain('Include Debug Logs');
	});

	it('keeps the native-sized selector, sidebar, URL and current page in sync', async () => {
		const originalUrl = window.location.href;
		window.history.replaceState(null, '', '/settings/library');
		const host = document.createElement('div');
		const root = createRoot(host);
		try {
			await act(async () => root.render(
				<QueryClientProvider client={new QueryClient()}><Settings /></QueryClientProvider>
			));
			const nav = host.querySelector('nav')!;
			const main = host.querySelector('main')!;
			const select = nav.querySelector('select')!;
			expect(select.options).toHaveLength(10);
			expect(select.value).toBe('library');

			main.scrollTop = 80;
			await act(async () => {
				select.value = 'privacy';
				select.dispatchEvent(new window.Event('change', {bubbles: true}));
			});
			expect(main.scrollTop).toBe(0);
			expect(window.location.pathname).toBe('/settings/privacy');
			expect(nav.querySelector('[aria-current="page"]')?.textContent).toBe('Privacy');
			expect(main.textContent).toContain('does not collect usage data');

			await act(async () => {
				window.history.replaceState(null, '', '/settings/advanced');
				window.dispatchEvent(new window.PopStateEvent('popstate'));
			});
			expect(select.value).toBe('advanced');
			expect(main.textContent).toContain('Include Debug Logs');
		} finally {
			await act(async () => root.unmount());
			window.history.replaceState(null, '', originalUrl);
		}
	});

	it('marks General with the number of pending adapter updates', async () => {
		const originalUrl = window.location.href;
		window.history.replaceState(null, '', '/settings/privacy');
		// The mocked useCoreQuery answers every query with appConfig, the store listing included.
		(appConfig as {updates?: number}).updates = 3;
		const host = document.createElement('div');
		const root = createRoot(host);
		try {
			await act(async () => root.render(
				<QueryClientProvider client={new QueryClient()}><Settings /></QueryClientProvider>
			));
			const general = [...host.querySelectorAll('nav a')].find(a => a.getAttribute('href') === '/settings/general')!;
			const badge = general.querySelector('[aria-label="3 updates"]');
			expect(badge?.textContent).toBe('3');
			const privacy = [...host.querySelectorAll('nav a')].find(a => a.getAttribute('href') === '/settings/privacy')!;
			expect(privacy.querySelector('[aria-label]')).toBeNull();
		} finally {
			delete (appConfig as {updates?: number}).updates;
			await act(async () => root.unmount());
			window.history.replaceState(null, '', originalUrl);
		}
	});

	it('pages render in Portuguese when the language is pt', async () => {
		await i18n.changeLanguage('pt');
		try {
			expect(render(<AdvancedSettings />)).toContain('Incluir logs de depuração');
		} finally {
			await i18n.changeLanguage('en');
		}
	});

	it('about links the privacy policy and terms in the UI language', async () => {
		const english = render(<AboutSettings />);
		expect(english).toContain('href="https://wingdrive.org/privacy/"');
		expect(english).toContain('href="https://wingdrive.org/service-terms/"');
		expect(english).toContain('Privacy policy');
		await i18n.changeLanguage('pt');
		try {
			const portuguese = render(<AboutSettings />);
			expect(portuguese).toContain('href="https://wingdrive.org/pt/privacy/"');
			expect(portuguese).toContain('href="https://wingdrive.org/pt/service-terms/"');
			expect(portuguese).toContain('Termos de serviço');
		} finally {
			await i18n.changeLanguage('en');
		}
	});
});
