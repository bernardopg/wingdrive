import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {afterEach, beforeEach, expect, it, mock} from 'bun:test';
import {act} from 'react';
import type {Root} from 'react-dom/client';
import {PlatformProvider, type Platform} from '../contexts/PlatformContext';
import {i18n} from '../i18n';

if (!GlobalRegistrator.isRegistered)
	GlobalRegistrator.register({url: 'http://localhost/'});
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT =
	true;
mock.module('../routes/explorer/hooks/useWingdrop', () => ({
	useWingdrop: () => ({paired: []})
}));
const {createRoot} = await import('react-dom/client');
const {Wingdrop} = await import('./Wingdrop');
const {validInvitation} = await import('./NearbyTransfer');
const invitation = 'a'.repeat(64) + '@192.168.1.2:3245';
const code = 'feed0123456789ab';
let node: HTMLDivElement;
let root: Root;
let update: (event: string[]) => void;
let finish: () => void;
const answer = mock(async (_value: string) => {});
const copy = mock(async (_value: string) => {});
const start = mock<NonNullable<Platform['nearby']>['start']>(
	async (_ip, invite, _title, change) => {
		update = change;
		change(['file', '/tmp/local.pdf']);
		change(invite ? ['code', code] : ['invite', invitation, '90']);
		await new Promise<void>((resolve) => {
			finish = resolve;
		});
	}
);
const nearby: NonNullable<Platform['nearby']> = {
	answer,
	copy,
	start,
	networks: async () => [['192.168.1.1', 'Wi-Fi']]
};
function button(text: string) {
	const element = Array.from(node.querySelectorAll('button')).find(
		(el) => el.textContent === text
	);
	if (!element) throw new Error('Missing button ' + text);
	return element;
}
async function click(text: string) {
	await act(async () => {
		button(text).click();
	});
}
async function fill(text: string) {
	const input = node.querySelector('textarea, input')!;
	const proto =
		input.tagName === 'TEXTAREA'
			? window.HTMLTextAreaElement.prototype
			: window.HTMLInputElement.prototype;
	await act(async () => {
		Object.getOwnPropertyDescriptor(proto, 'value')!.set!.call(input, text);
		input.dispatchEvent(new window.Event('input', {bubbles: true}));
	});
}
async function end(result: string) {
	await act(async () => {
		update([result]);
		finish();
	});
}
beforeEach(async () => {
	await i18n.changeLanguage('en');
	node = document.createElement('div');
	document.body.append(node);
	root = createRoot(node);
	await act(async () =>
		root.render(
			<PlatformProvider
				platform={{
					platform: 'tauri',
					nearby,
					openLink: () => {},
					confirm: () => {},
					convertFileSrc: (p) => p
				}}
			>
				<Wingdrop />
			</PlatformProvider>
		)
	);
});
afterEach(async () => {
	await act(async () => root.unmount());
	node.remove();
	start.mockClear();
	answer.mockClear();
	copy.mockClear();
});

it('only accepts private IPv4 invitations with a valid port', () => {
	expect(validInvitation(invitation)).toBeTrue();
	for (const address of [
		'127.0.0.1:80',
		'192.168.1.5:0',
		'192.168.2.3:65536',
		'10.0.0.256:88',
		'172.32.1.2:1',
		'8.8.8.8:443'
	]) {
		expect(validInvitation('a'.repeat(64) + '@' + address)).toBeFalse();
	}
});
it('opens the picker only with a complete invite and displays the sender code', async () => {
	await fill('invalid');
	expect(button('Choose a file to send').disabled).toBeTrue();
	await fill(invitation);
	await click('Choose a file to send');
	expect(start.mock.calls[0].slice(0, 2)).toEqual([
		'192.168.1.1',
		invitation
	]);
	expect(node.textContent).toContain(code);
	expect(button('Receive').disabled).toBeTrue();
	await act(async () => update(['progress', '512', '1024']));
	expect(node.querySelector('progress')?.position).toBe(0.5);
	await end('done');
	await click('Transfer another file');
	expect(node.querySelector('textarea')?.value).toBe('');
});
it('keeps the receiver code private and requires explicit approval', async () => {
	await click('Receive');
	await click('Choose destination and create invitation');
	await click('Copy invitation');
	expect(copy).toHaveBeenCalledWith(invitation);
	await act(async () => update(['offer', '<script>.pdf', '2048']));
	expect(node.textContent).toContain('<script>.pdf');
	expect(node.querySelector('script')).toBeNull();
	expect(node.textContent).not.toContain(code);
	await fill('abc');
	expect(button('Confirm and save').disabled).toBeTrue();
	await fill(code.toUpperCase());
	expect(answer).not.toHaveBeenCalled();
	await click('Confirm and save');
	expect(answer).toHaveBeenCalledWith(code);
	await end('done');
});
it('declines without a code, clears an expired invite and cancels on close', async () => {
	await click('Receive');
	await click('Choose destination and create invitation');
	await act(async () => update(['offer', 'test.jpg', '100']));
	await click('Decline');
	expect(answer).toHaveBeenCalledWith('decline');
	await end('declined');
	await click('Start over');
	await click('Choose destination and create invitation');
	await end('expired');
	expect(node.textContent).not.toContain(invitation);
	await click('Start over');
	await click('Choose destination and create invitation');
	await act(async () => root.render(null));
	expect(answer).toHaveBeenLastCalledWith('cancel');
	finish();
});
it('keeps the existing paired panel accessible in Portuguese', async () => {
	await act(async () => {
		await i18n.changeLanguage('pt');
	});
	await click('Pareados');
	expect(node.textContent).toContain(i18n.t('dialogs:wingdrop.noDevices'));
	expect(start).not.toHaveBeenCalled();
});

it('does not offer to overwrite an existing destination', async () => {
	await click('Receive');
	await click('Choose destination and create invitation');
	await end('exists');
	expect(node.textContent).toContain(
		'This file already exists. Choose another name.'
	);
	expect(node.textContent).not.toContain(invitation);
	expect(answer).not.toHaveBeenCalled();
	await click('Start over');
	expect(
		button('Choose destination and create invitation').disabled
	).toBeFalse();
});
