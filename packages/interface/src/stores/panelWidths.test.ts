import '../__tests__/harness';
import {describe, expect, test} from 'bun:test';

import {
	fitPanelWidths,
	MIN_CONTENT_WIDTH,
	MIN_SPLIT_WITH_PANEL_WIDTH,
	PANEL_LIMITS,
	useCompactPanel
} from './panelWidths';

const both = {sidebar: true, inspector: true};

describe('fitPanelWidths', () => {
	test('keeps the chosen widths while the window has room', () => {
		const {widths, max} = fitPanelWidths({sidebar: 300, inspector: 400}, both, 1600);
		expect(widths).toEqual({sidebar: 300, inspector: 400});
		expect(max).toEqual({sidebar: PANEL_LIMITS.sidebar.max, inspector: PANEL_LIMITS.inspector.max});
	});

	test('leaves the folder view its minimum in a smaller window', () => {
		const available = 1000;
		const {widths} = fitPanelWidths({sidebar: 400, inspector: 560}, both, available);
		expect(available - widths.sidebar - widths.inspector).toBe(MIN_CONTENT_WIDTH);
		expect(widths.inspector).toBeGreaterThanOrEqual(PANEL_LIMITS.inspector.min);
	});

	test('draws a hidden panel with no width and gives its room to the other', () => {
		const {widths} = fitPanelWidths({sidebar: 420, inspector: 560}, {sidebar: false, inspector: true}, 920);
		expect(widths).toEqual({sidebar: 0, inspector: 560});
	});

	test('falls back to the default for a width that is not a number', () => {
		const {widths} = fitPanelWidths({sidebar: Number.NaN, inspector: 9999}, both, 3000);
		expect(widths).toEqual({sidebar: PANEL_LIMITS.sidebar.default, inspector: PANEL_LIMITS.inspector.max});
	});

	test('leaves two folder views their minimum in a split window', () => {
		for (const available of [1150, 1280, 1920]) {
			const {widths} = fitPanelWidths({sidebar: 420, inspector: 560}, both, available, 2);
			expect(available - widths.sidebar - widths.inspector).toBeGreaterThanOrEqual(2 * MIN_CONTENT_WIDTH);
		}
		const {widths} = fitPanelWidths({sidebar: 420, inspector: 280}, {sidebar: true, inspector: false}, MIN_SPLIT_WITH_PANEL_WIDTH, 2);
		expect(widths.sidebar).toBe(PANEL_LIMITS.sidebar.default);
	});
});

describe('useCompactPanel', () => {
	const store = () => useCompactPanel.getState();

	test('closes the panel when there is no room and brings the sidebar back', () => {
		store().setCramped(true);
		expect(store().panel).toBeNull();
		store().setPanel('inspector');
		store().setCramped(true);
		expect(store().panel).toBe('inspector');
		store().setCramped(false);
		expect(store().panel).toBe('sidebar');
	});
});
