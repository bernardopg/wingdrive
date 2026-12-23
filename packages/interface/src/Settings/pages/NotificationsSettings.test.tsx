import {afterEach, expect, test} from 'bun:test';
import {DEFAULT_NOTIFICATIONS, type UpdateAppConfigInput} from '@wingdrive/ts-client';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';

import {cleanup, click, fakeDaemon, mount, waitFor, waitForText} from '../../__tests__/harness';

const {NotificationsSettings} = await import('./NotificationsSettings');
const {PlatformProvider} = await import('../../contexts/PlatformContext');

afterEach(cleanup);

function find(label: string): HTMLButtonElement | undefined {
	const labelled = [...document.querySelectorAll('label')].find((l) => l.textContent?.trim() === label);
	return (labelled?.control ?? document.querySelector(`[aria-label="${label}"]`) ?? undefined) as
		| HTMLButtonElement
		| undefined;
}

function control(label: string): HTMLButtonElement {
	const node = find(label);
	if (!node) throw new Error(`Missing control for ${label}`);
	return node;
}

async function render(notifications: unknown, desktop: boolean) {
	const saved: UpdateAppConfigInput[] = [];
	const daemon = fakeDaemon({
		'query:config.app.get': () => ({notifications}),
		'action:config.app.update.input': (input: unknown) => {
			saved.push(input as UpdateAppConfigInput);
			return {success: true, message: 'saved', requires_restart: false};
		}
	});
	const platform = {
		platform: desktop ? ('tauri' as const) : ('web' as const),
		openLink: () => {},
		...(desktop ? {showDesktopNotification: async () => {}} : {})
	};
	const queryClient = new QueryClient();
	await mount(<NotificationsSettings />, {
		daemon,
		wrap: (child) => (
			<QueryClientProvider client={queryClient}>
				<PlatformProvider platform={platform}>{child}</PlatformProvider>
			</QueryClientProvider>
		)
	});
	await waitForText('By kind of task');
	return saved;
}

test('each kind of task has its own notification and sound switch', async () => {
	const saved = await render(DEFAULT_NOTIFICATIONS, true);
	await click(control('Copy and move: sound'));
	await waitFor(() => saved.length === 1);
	expect(saved[0]).toEqual({notifications_categories: [{category: 'transfers', sound: false}]});
	await click(control('Wingdrop: notification'));
	await waitFor(() => saved.length === 2);
	expect(saved[1]).toEqual({notifications_categories: [{category: 'wingdrop', notify: false}]});
});

test('a general switch that is off disables what depends on it', async () => {
	await render({...DEFAULT_NOTIFICATIONS, enabled: false}, true);
	expect(control('Copy and move: notification').disabled).toBe(true);
	expect(control('Notify while WingDrive is in front').disabled).toBe(true);
	expect(control('Copy and move: sound').disabled).toBe(false);
});

test('the web UI offers sounds only', async () => {
	await render(DEFAULT_NOTIFICATIONS, false);
	expect(find('System notifications')).toBeUndefined();
	expect(find('Copy and move: notification')).toBeUndefined();
	expect(find('Copy and move: sound')).toBeDefined();
});

test('a daemon without these settings shows the defaults', async () => {
	await render(undefined, true);
	expect(control('Sounds').getAttribute('aria-checked')).toBe('true');
	expect(control('Include automatic tasks').getAttribute('aria-checked')).toBe('false');
});
