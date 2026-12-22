import {GlobalRegistrator} from '@happy-dom/global-registrator';
import type {MirrorRequest, MirrorView} from '@wingdrive/ts-client';
import {afterEach, beforeEach, expect, it, mock} from 'bun:test';
import {act, type ReactNode} from 'react';

if (!GlobalRegistrator.isRegistered) GlobalRegistrator.register();
Object.assign(globalThis, {IS_REACT_ACT_ENVIRONMENT: true});
const {createRoot} = await import('react-dom/client');
let row: MirrorView;
let library: string;
const writes: MirrorRequest[] = [];
const refresh = mock(() => {});
mock.module('../../i18n', () => ({
	useTranslation: () => ({t: (key: string) => key})
}));
mock.module('./ExplorerDialog', () => ({
	ExplorerDialog: ({children}: {children: ReactNode}) => children
}));
mock.module('../../contexts/WingDriveContext', () => ({
	useWingDriveClient: () => ({getCurrentLibraryId: () => library}),
	useLibraryQuery: () => ({
		data: {library_id: 'local', mirrors: [row]},
		refetch: refresh
	}),
	useLibraryMutation: () => ({
		mutate(value: MirrorRequest, callbacks: {onSettled(): void}) {
			writes.push(value);
			callbacks.onSettled();
		}
	})
}));
const {MirrorPanel} = await import('./MirrorPanel');
let host: HTMLDivElement;
let root: ReturnType<typeof createRoot>;
const show = () =>
	act(async () =>
		root.render(<MirrorPanel close={() => {}} folder="/src" />)
	);
const click = (text: string) =>
	act(async () => {
		const element = Array.from(host.querySelectorAll('button')).find(
			(b) => b.textContent === 'mirror.' + text
		);
		if (!element) throw new Error(text);
		element.click();
	});
beforeEach(async () => {
	library = 'local';
	writes.length = 0;
	refresh.mockClear();
	row = {
		id: 'pair',
		source: '/src',
		target: '/dst',
		enabled: true,
		use_index_rules: false,
		generation: 1,
		running: false,
		completed: 1,
		total: 1,
		recovery_required: false,
		history: [
			{
				generation: 1,
				status: 'verified',
				copied: 1,
				removed: 0,
				bytes: 12,
				started: '2026-12-21T12:00:00Z',
				elapsed_ms: 120,
				receipt: 'previous'
			}
		],
		policy: {
			minutes: 5,
			next_at: 0,
			conflicts: [],
			outcome: 'verified',
			generation: 1,
			automatic: false,
			cleanup_approved: false
		},
		transferred: 12,
		elapsed_ms: 120,
		verified_bytes: 12
	};
	host = document.createElement('div');
	document.body.append(host);
	root = createRoot(host);
	await show();
});
afterEach(async () => {
	await act(async () => root.unmount());
	host.remove();
});

it('requires separate confirmation for a restore and rejects a stale library', async () => {
	await click('restore');
	expect(writes).toHaveLength(0);
	await click('confirmRestore');
	expect(writes).toEqual([
		{
			library_id: 'local',
			command: {Recover: {id: 'pair', receipt: 'previous'}}
		}
	]);
	library = 'other';
	await click('preview');
	expect(writes).toHaveLength(1);
	expect(refresh).toHaveBeenCalledTimes(1);
});

it('only forgets a pair after explicit confirmation', async () => {
	await click('remove');
	await click('cancel');
	expect(writes).toHaveLength(0);
	await click('remove');
	await click('forget');
	expect(writes[0].command).toEqual({Remove: {id: 'pair'}});
});

it('stops automatic copies without disabling the pair', async () => {
	await click('stopSchedule');
	expect(writes[0].command).toEqual({Schedule: {id: 'pair', minutes: 0}});
	await click('disable');
	expect(writes[1].command).toEqual({Enable: {id: 'pair', enabled: false}});
});

it('keeps replacement consent separate from target cleanup', async () => {
	row.plan = 'reviewed';
	row.summary = {
		replacements: 1,
		removals: 1,
		conflicts: 0,
		bytes_to_copy: 12,
		bytes_to_retain: 10,
		operations: []
	};
	await show();
	await click('apply');
	expect(writes).toHaveLength(0);
	const [resolve, remove] = Array.from(
		host.querySelectorAll<HTMLInputElement>('article input[type=checkbox]')
	);
	await act(async () => resolve.click());
	await click('apply');
	expect(writes[0].command).toEqual({
		Confirm: {id: 'pair', plan: 'reviewed', remove: false}
	});
	await act(async () => remove.click());
	await click('applyRemove');
	expect(writes[1].command).toEqual({
		Confirm: {id: 'pair', plan: 'reviewed', remove: true}
	});
	await click('cancel');
	expect(writes[2].command).toEqual({Cancel: {id: 'pair', plan: 'reviewed'}});
});
