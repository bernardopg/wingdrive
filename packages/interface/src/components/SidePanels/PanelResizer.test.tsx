import {act, byRole, cleanup, doubleClick, mount, press} from '../../__tests__/harness';
import {afterEach, beforeEach, describe, expect, test} from 'bun:test';

import {PANEL_LIMITS, usePanelWidthsStore, type SidePanel} from '../../stores/panelWidths';

const {PanelResizer} = await import('./PanelResizer');

let dragged: (number | null)[] = [];
let resized: number[] = [];
beforeEach(() => {
	dragged = [];
	resized = [];
});
afterEach(cleanup);

async function handle(panel: SidePanel, width = 260, max = 400) {
	await mount(
		<PanelResizer
			panel={panel}
			controls="panel"
			width={width}
			max={max}
			onDrag={(value) => dragged.push(value)}
			onResize={(value) => resized.push(value)}
		/>
	);
	return byRole('separator', panel === 'sidebar' ? 'Resize sidebar' : 'Resize inspector');
}

async function pointer(target: Element, type: string, clientX: number) {
	await act(async () => {
		target.dispatchEvent(new PointerEvent(type, {bubbles: true, button: 0, pointerId: 1, clientX}));
	});
}

describe('PanelResizer', () => {
	test('follows the pointer and saves the width when it is released', async () => {
		const edge = await handle('sidebar');
		await pointer(edge, 'pointerdown', 260);
		await pointer(edge, 'pointermove', 300);
		expect(resized).toEqual([]);
		await pointer(edge, 'pointerup', 300);
		expect(dragged).toEqual([300, null]);
		expect(resized).toEqual([300]);
	});

	test('stops at the limits', async () => {
		const edge = await handle('sidebar');
		await pointer(edge, 'pointerdown', 260);
		await pointer(edge, 'pointermove', 2000);
		await pointer(edge, 'pointermove', 0);
		expect(dragged).toEqual([400, PANEL_LIMITS.sidebar.min]);
	});

	test('widens the Inspector towards the left', async () => {
		const edge = await handle('inspector', 280);
		await pointer(edge, 'pointerdown', 900);
		await pointer(edge, 'pointermove', 850);
		expect(dragged).toEqual([330]);
	});

	test('Escape gives up the drag and saves nothing', async () => {
		const edge = await handle('sidebar');
		await pointer(edge, 'pointerdown', 260);
		await pointer(edge, 'pointermove', 300);
		await press(window, 'Escape');
		await pointer(edge, 'pointerup', 300);
		expect(dragged).toEqual([300, null]);
		expect(resized).toEqual([]);
	});

	test('a click that does not move changes nothing', async () => {
		const edge = await handle('sidebar');
		await pointer(edge, 'pointerdown', 260);
		await pointer(edge, 'pointerup', 260);
		expect(resized).toEqual([]);
	});

	test('resizes with the keyboard and goes back to the default', async () => {
		const edge = await handle('sidebar');
		await press(edge, 'ArrowRight');
		await press(edge, 'ArrowLeft', {shiftKey: true});
		await press(edge, 'Home');
		await press(edge, 'End');
		await press(edge, 'Enter');
		await doubleClick(edge);
		const {min, default: normal} = PANEL_LIMITS.sidebar;
		expect(resized).toEqual([276, 196, min, 400, normal, normal]);
	});

	test('keeps its arrow keys away from the Explorer', async () => {
		const edge = await handle('inspector', 280);
		let leaked = 0;
		const listener = () => leaked++;
		window.addEventListener('keydown', listener);
		await press(edge, 'ArrowLeft');
		window.removeEventListener('keydown', listener);
		expect(leaked).toBe(0);
		expect(resized).toEqual([296]);
	});

	test('announces its value and range', async () => {
		const edge = await handle('sidebar');
		expect(edge.tabIndex).toBe(0);
		expect(edge.getAttribute('aria-valuenow')).toBe('260');
		expect(edge.getAttribute('aria-valuemax')).toBe('400');
		expect(edge.getAttribute('aria-valuetext')).toBe('260 pixels');
	});
});

test('the chosen width is saved on this device', () => {
	usePanelWidthsStore.getState().setWidth('sidebar', 5000);
	const saved = JSON.parse(localStorage.getItem('wingdrive-panel-widths')!);
	expect(saved.state.widths.sidebar).toBe(PANEL_LIMITS.sidebar.max);
	usePanelWidthsStore.getState().setWidth('sidebar', PANEL_LIMITS.sidebar.default);
});
