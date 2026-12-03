import {afterEach, expect, mock, test} from 'bun:test';
import type {ComponentProps} from 'react';
import type {DndContext, DragEndEvent} from '@dnd-kit/core';
import {act, button, cleanup, fileFixture, waitFor, waitForText} from '../__tests__/harness';
import type {WingPath} from '@wingdrive/ts-client';

type SensorProps = ComponentProps<typeof DndContext>;
let sensors: SensorProps;
const dndKit = await import('@dnd-kit/core');
mock.module('@dnd-kit/core', () => ({
	...dndKit,
	DndContext: (props: SensorProps) => {
		sensors = props;
		return props.children;
	},
	DragOverlay: ({children}: ComponentProps<typeof dndKit.DragOverlay>) => children
}));

const {mountApp, homeWing} = await import('../__tests__/appHarness');
const {useSidebarStore} = await import('@wingdrive/ts-client');

afterEach(cleanup);

const local = (path: string): WingPath => ({Physical: {device_slug: 'laptop', path}});
const report = fileFixture({name: 'report', extension: 'pdf', wing_path: local('/home/user/Documents/report.pdf')});
const source = {type: 'explorer-file', file: report, wdPath: report.wing_path, name: 'report.pdf', gridSize: 120};
const rect = {width: 100, height: 100, top: 0, right: 100, bottom: 100, left: 0};

function gesture(current: Record<string, unknown> | undefined, id = report.id): DragEndEvent {
	return {
		activatorEvent: new MouseEvent('pointerdown', {clientX: 30, clientY: 40}),
		active: {id, data: {current}, rect: {current: {initial: rect, translated: rect}}},
		collisions: null,
		delta: {x: 0, y: 0, scaleX: 1, scaleY: 1},
		over: null
	};
}

async function drop(event: DragEndEvent, target: Record<string, unknown>, id = 'target') {
	await act(async () => sensors.onDragStart?.(event));
	await act(async () => sensors.onDragEnd?.({...event, over: {id, data: {current: target}, rect, disabled: false}}));
}

test('hands a file selection to the OS once when dragged past the viewport', async () => {
	const startFileDrag = mock(async (_paths: string[]) => {throw new Error('OS drag unavailable');});
	const app = await mountApp({platform: {startFileDrag}});
	try {
		const map = fileFixture({name: 'map', wing_path: local('/home/user/Documents/map.png')});
		const event = gesture({...source, selectedFiles: [report, map]});
		await act(async () => sensors.onDragStart?.(event));
		expect(app.text()).toContain('report.pdf');
		await act(async () => sensors.onDragMove?.(event));
		expect(startFileDrag).not.toHaveBeenCalled();

		const outside = {...event, delta: {...event.delta, x: -40}};
		await act(async () => {
			sensors.onDragMove?.(outside);
			sensors.onDragMove?.(outside);
		});
		expect(startFileDrag).toHaveBeenCalledTimes(1);
		expect(startFileDrag).toHaveBeenCalledWith(['/home/user/Documents/report.pdf', '/home/user/Documents/map.png']);
		await waitForText('Could not drag the files out of WingDrive');
		await act(async () => sensors.onDragCancel?.(event));
		expect(app.text()).not.toContain('report.pdf');
	} finally {
		app.unmount();
	}
}, 15_000);

test('ignores drops onto the same folder and opens a move for another local folder', async () => {
	const app = await mountApp({answers: {
		'query:files.by_path': null,
		'query:files.preflight': {files: 1, bytes: 2048, conflicts: 0, items: [], truncated: false, last_copies: null, unknown_files: null}
	}});
	try {
		await drop(gesture(source), {type: 'tab', targetPath: local('/home/user/Documents')});
		expect(app.text()).not.toContain('If files already exist:');
		await drop(gesture(source), {action: 'move-into', targetPath: local('/home/user/Archive')});
		await waitForText('If files already exist:');
		expect(button('Move')).toBeTruthy();
		expect(app.daemon.callsTo('query:files.preflight').length).toBeGreaterThan(0);
	} finally {
		app.unmount();
	}
}, 15_000);

test('pins a file and adds a palette item without moving the source', async () => {
	const app = await mountApp({answers: {'action:wings.add_item.input': {}}});
	try {
		await drop(gesture(source), {action: 'add-to-wing', wingId: homeWing.id});
		await drop(gesture({type: 'palette-item', itemType: 'Favorites'}, 'favorites'), {groupId: 'group-locations'});
		await waitFor(() => app.daemon.callsTo('action:wings.add_item.input').length === 2, 'both wing additions');
		expect(app.daemon.callsTo('action:wings.add_item.input')).toEqual([
			{wing_id: homeWing.id, group_id: null, item_type: {Path: {wing_path: report.wing_path}}},
			{wing_id: homeWing.id, group_id: 'group-locations', item_type: 'Favorites'}
		]);
		expect(app.daemon.callsTo('action:files.move.input')).toEqual([]);
	} finally {
		app.unmount();
	}
}, 15_000);

test('reorders dynamic sidebar entries only within their own group', async () => {
	const app = await mountApp();
	const groupId = 'test-dynamic-group';
	const order = () => useSidebarStore.getState().dynamicItemOrder[groupId];
	const event = gesture({type: 'sidebar-dynamic', groupId, ids: ['a', 'b', 'c'], itemId: 'a', label: 'A'}, 'a');
	try {
		await drop(event, {type: 'sidebar-dynamic', groupId: 'other-group', itemId: 'c'}, 'c');
		expect(order()).toBeUndefined();
		await drop(event, {type: 'sidebar-dynamic', groupId, itemId: 'c'}, 'c');
		expect(order()).toEqual(['b', 'c', 'a']);
	} finally {
		app.unmount();
	}
}, 15_000);
