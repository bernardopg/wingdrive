import {afterEach, expect, test} from 'bun:test';
import type {UpdateAppConfigInput} from '@wingdrive/ts-client';
import {QueryClient, QueryClientProvider} from '@tanstack/react-query';

import {cleanup, click, fakeDaemon, mount, waitFor, waitForText} from '../../__tests__/harness';

const {AdapterUpdatesSection} = await import('./AdapterUpdatesSection');

afterEach(cleanup);

function control(label: string): HTMLElement {
	const node = [...document.querySelectorAll('label')].find((l) => l.textContent?.trim() === label);
	if (!node?.control) throw new Error(`Missing control for ${label}`);
	return node.control as HTMLElement;
}

function daemon(settings: {check: boolean; notify: boolean; auto_install: boolean}, updates: number) {
	const saved: UpdateAppConfigInput[] = [];
	let current = settings;
	const fake = fakeDaemon({
		'query:config.app.get': () => ({adapter_updates: current}),
		'query:adapters.store.list': {sequence: 3, isolation: 'none', generated_at: null, adapters: [], updates},
		'action:config.app.update.input': (input: unknown) => {
			const patch = input as UpdateAppConfigInput;
			saved.push(patch);
			current = {
				check: patch.adapter_updates_check ?? current.check,
				notify: patch.adapter_updates_notify ?? current.notify,
				auto_install: patch.adapter_updates_auto_install ?? current.auto_install
			};
			return {success: true, message: 'saved', requires_restart: false};
		}
	});
	return {fake, saved};
}

async function render(fake: ReturnType<typeof fakeDaemon>) {
	const queryClient = new QueryClient();
	return mount(<AdapterUpdatesSection />, {
		daemon: fake,
		wrap: (child) => <QueryClientProvider client={queryClient}>{child}</QueryClientProvider>
	});
}

test('shows pending adapter updates and saves each setting in the daemon', async () => {
	const {fake, saved} = daemon({check: true, notify: true, auto_install: false}, 2);
	await render(fake);
	await waitForText('2 installed adapters have an update');
	expect(control('Check adapters for updates').getAttribute('aria-checked')).toBe('true');
	expect(control('Notify me about adapter updates').getAttribute('aria-checked')).toBe('true');
	expect(control('Install adapter updates automatically').getAttribute('aria-checked')).toBe('false');
	await click(control('Install adapter updates automatically'));
	await waitFor(() => saved.length === 1);
	expect(saved).toEqual([{adapter_updates_auto_install: true}]);
	await waitFor(() => control('Install adapter updates automatically').getAttribute('aria-checked') === 'true');
	await click(control('Notify me about adapter updates'));
	await waitFor(() => saved.length === 2);
	expect(saved.at(-1)).toEqual({adapter_updates_notify: false});
});

test('turning checks off disables notifications and automatic installs', async () => {
	const {fake} = daemon({check: false, notify: true, auto_install: false}, 0);
	await render(fake);
	await waitForText('Installed adapters are up to date');
	expect((control('Notify me about adapter updates') as HTMLButtonElement).disabled).toBe(true);
	expect((control('Install adapter updates automatically') as HTMLButtonElement).disabled).toBe(true);
	expect((control('Check adapters for updates') as HTMLButtonElement).disabled).toBe(false);
});

test('renders nothing until the daemon config loads', async () => {
	const fake = fakeDaemon({'query:adapters.store.list': {sequence: null, isolation: 'none', generated_at: null, adapters: [], updates: 0}});
	const mounted = await render(fake);
	expect(mounted.host.textContent).toBe('');
});
