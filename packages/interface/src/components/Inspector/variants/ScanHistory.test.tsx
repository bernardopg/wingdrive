import {GlobalRegistrator} from '@happy-dom/global-registrator';
import {afterEach, beforeEach, expect, mock, test} from 'bun:test';
import type {Root} from 'react-dom/client';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
(globalThis as {IS_REACT_ACT_ENVIRONMENT?: boolean}).IS_REACT_ACT_ENVIRONMENT =
	true;
const mutateAsync = mock(async (_input: unknown) => ({}));
let readable = true;
mock.module('../../../contexts/WingDriveContext', () => ({
	useLibraryMutation: () => ({mutateAsync}),
	useLibraryQuery: ({
		type,
		input
	}: {
		type: string;
		input: {before?: number; patterns?: string[]};
	}) => ({
		refetch: async () => {},
		data: type === 'devices.list' ? [{slug: 'id-of-studio', name: 'Studio'}] : {
			local: true,
			readable,
			next: input.before ? null : 5,
			scans: [
				{
					id: input.before ? 4 : 5,
					started: 12345,
					status: input.before ? 'failed' : 'completed',
					files: input.before ? null : 0
				}
			],
			review: input.patterns
				? {token: 'reviewed', matches: 1, examples: ['cache/file.tmp']}
				: null
		}
	})
}));
mock.module('@wingdrive/primitives', () => ({
	toast: {success: mock(), error: mock()}
}));
const {act} = await import('react');
const {createRoot} = await import('react-dom/client');
const {i18n} = await import('../../../i18n');
const {DeviceName, ScanHistory, Exclusions} = await import('./ScanHistory');
let root: Root;
let node: HTMLDivElement;
beforeEach(async () => {
	await i18n.changeLanguage('en');
	node = document.createElement('div');
	document.body.append(node);
	root = createRoot(node);
	readable = true;
	mutateAsync.mockClear();
});
afterEach(async () => {
	await act(async () => root.unmount());
	node.remove();
});
async function click(label: string) {
	const button = Array.from(node.querySelectorAll('button')).find(
		(b) => b.textContent === label
	);
	if (!button) throw new Error(label);
	await act(async () => {
		button.click();
	});
}
test('history distinguishes an empty scan from a failure on the older page', async () => {
	await act(async () => root.render(<ScanHistory id="local" />));
	expect(node.textContent).toContain('0 files');
	await click('Older');
	expect(node.textContent).toContain('Failed');
	expect(node.textContent).not.toContain('0 files');
	await click('Newer');
	expect(node.textContent).toContain('Completed');
});
test('saving uses the reviewed patterns and token, editing invalidates approval', async () => {
	await act(async () =>
		root.render(<Exclusions id="local" current="*.tmp" />)
	);
	await click('Review changes');
	expect(node.textContent).toContain('cache/file.tmp');
	expect(mutateAsync).not.toHaveBeenCalled();
	const area = node.querySelector('textarea')!;
	await act(async () => {
		Object.getOwnPropertyDescriptor(
			window.HTMLTextAreaElement.prototype,
			'value'
		)!.set!.call(area, '*.txt');
		area.dispatchEvent(new window.Event('input', {bubbles: true}));
	});
	expect(node.textContent).not.toContain('Save and rescan');
	await click('Discard edits');
	await click('Review changes');
	await click('Save and rescan');
	expect(mutateAsync).toHaveBeenCalledWith({
		location_id: 'local',
		patterns: ['*.tmp'],
		token: 'reviewed'
	});
});
test('unverified access disables the editor', async () => {
	readable = false;
	await act(async () => root.render(<Exclusions id="local" current="" />));
	expect(node.querySelector('fieldset')?.disabled).toBeTrue();
});

test('a device shows by its name, and by what the path has when it is not in the list', async () => {
	await act(async () => root.render(<DeviceName slug="id-of-studio" />));
	expect(node.textContent).toBe('Studio');
	await act(async () => root.render(<DeviceName slug="gone" />));
	expect(node.textContent).toBe('gone');
});
