import {act, allByRole, button, cleanup, fakeLayout, mount, press, settle} from '../../__tests__/harness';
import {GearSix, Palette, Trash} from '@phosphor-icons/react';
import {afterEach, describe, expect, test} from 'bun:test';

import type {ToolbarAction} from './SidebarToolbar';

const {fitToolbar, SidebarToolbar} = await import('./SidebarToolbar');

let restore: (() => void) | undefined;
afterEach(() => {
	cleanup();
	restore?.();
	restore = undefined;
});

const chosen: string[] = [];
const actions: ToolbarAction[] = [
	{id: 'sync', control: <button type="button">Sync</button>},
	{id: 'settings', icon: GearSix, label: 'Settings', onSelect: () => chosen.push('settings')},
	{id: 'trash', icon: Trash, label: 'Trash', onSelect: () => chosen.push('trash')},
	{id: 'jobs', control: <button type="button">Jobs</button>},
	{id: 'customize', icon: Palette, label: 'Customize', onSelect: () => chosen.push('customize')}
];
const ids = (list: ToolbarAction[]) => list.map(({id}) => id);

describe('SidebarToolbar', () => {
	test('shows everything without a menu when it fits', async () => {
		restore = fakeLayout(400);
		await mount(<SidebarToolbar actions={actions} />);
		expect(allByRole('button').length).toBe(actions.length);
	});

	test('moves the last actions to the menu, never the ones with a popover', () => {
		const {visible, overflow} = fitToolbar(actions, 150);
		expect(ids(visible)).toEqual(['sync', 'settings', 'trash', 'jobs']);
		expect(ids(overflow)).toEqual(['customize']);
		expect(ids(fitToolbar(actions, 0).visible)).toEqual(['sync', 'jobs']);
	});

	test('runs an action from the menu with the keyboard', async () => {
		restore = fakeLayout(150);
		await mount(<SidebarToolbar actions={actions} />);
		const more = button('More actions');
		expect(more.getAttribute('aria-haspopup')).toBe('menu');
		await press(more, 'Enter');
		const items = allByRole('menuitem');
		expect(items.map((item) => item.textContent)).toEqual(['Customize']);
		await act(async () => items[0]!.click());
		await settle();
		expect(chosen).toEqual(['customize']);
	});
});
